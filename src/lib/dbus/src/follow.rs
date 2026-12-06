//! A copy of one service's D-Bus objects, kept current from its signals.
//!
//! BlueZ, iwd and bluez-alsa publish their objects through the standard
//! `ObjectManager` (at `/`, or `/org/bluealsa`) and announce every change: `InterfacesAdded`,
//! `InterfacesRemoved`, and `PropertiesChanged` on the object. A
//! `Follower` reads the whole tree once, then applies those signals to its
//! copy and calls the service's `changed` function after each one, so the
//! service's loop sleeps until something really changes instead of reading
//! everything every second.
//!
//! - It subscribes before reading, so a change made meanwhile isn't missed
//!   (it may be applied twice, which changes nothing).
//! - Signals are taken only from the service's current unique bus name:
//!   zbus can't match a well-known name itself.
//! - The service restarting (`NameOwnerChanged`) drops the copy, and it is
//!   read again from the new instance; the service gone, `objects` is
//!   `None`.
//! - The bus going away drops the copy too; it is read again on the next
//!   connection.
//! - Invalidated properties (`PropertiesChanged`'s third argument; BlueZ
//!   and iwd send their values instead) are removed from the copy.
//!
//! Signals are read as they come, never behind a lock held across a D-Bus
//! call: zbus stops reading the connection while a subscription's queue is
//! full, which would block every call on it.

use crate::{managed_objects, name_owner, Objects, Props, SystemBus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::OwnedObjectPath;
use zbus::MatchRule;

/// Queued signals per subscription before zbus pushes back: a scan can
/// bring many at once.
const QUEUE: usize = 4096;

#[derive(Default)]
struct Tree {
    /// The service's unique bus name; `None` while nobody owns it.
    owner: Option<String>,
    objects: Option<Objects>,
}

type Changed = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Follower {
    tree: Arc<Mutex<Tree>>,
}

impl Follower {
    /// Follow `service`'s objects (its ObjectManager at `root`) on `bus`;
    /// `changed` runs, on the follower's threads, after every change.
    pub fn start(
        bus: &'static SystemBus,
        service: &'static str,
        root: &'static str,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let f = Self {
            tree: Arc::default(),
        };
        let changed: Changed = Arc::new(changed);
        let tree = f.tree.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("follow {service}"))
            .spawn(move || run(bus, service, root, &tree, &changed));
        if let Err(e) = spawned {
            log::error!("dbus: can't follow {service}: {e}");
        }
        f
    }

    /// The service's objects now; `None` while the service or the bus
    /// isn't there.
    pub fn objects(&self) -> Option<Objects> {
        self.tree.lock().unwrap().objects.clone()
    }
}

/// Follow forever, one bus connection after another.
fn run(
    bus: &'static SystemBus,
    service: &'static str,
    root: &'static str,
    tree: &Arc<Mutex<Tree>>,
    changed: &Changed,
) {
    loop {
        let conn = bus.wait();
        if let Err(e) = follow(&conn, service, root, tree, changed) {
            log::warn!("dbus: following {service}: {e}");
        }
        // The connection broke (or couldn't subscribe): nothing is known
        // until the next one.
        *tree.lock().unwrap() = Tree::default();
        changed();
        bus.reset();
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// Follow on one connection, until it breaks.
fn follow(
    conn: &Connection,
    service: &'static str,
    root: &'static str,
    tree: &Arc<Mutex<Tree>>,
    changed: &Changed,
) -> zbus::Result<()> {
    let signals = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(service)?
        .build();
    let signals = MessageIterator::for_match_rule(signals, conn, Some(QUEUE))?;
    let owners = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, service)?
        .build();
    let owners = MessageIterator::for_match_rule(owners, conn, Some(64))?;

    // Owner changes on their own thread; it ends with the connection.
    {
        let (conn, tree, changed) = (conn.clone(), tree.clone(), changed.clone());
        std::thread::Builder::new()
            .name(format!("owner {service}"))
            .spawn(move || {
                for msg in owners.flatten() {
                    let Ok((_, _, new)) = msg.body().deserialize::<(String, String, String)>()
                    else {
                        continue;
                    };
                    let new = (!new.is_empty()).then_some(new);
                    reload(&conn, service, root, &tree, new);
                    changed();
                }
            })?;
    }

    // Now that every change is queued: who owns it, and what it has.
    let owner = name_owner(conn, service)?;
    reload(conn, service, root, tree, owner);
    changed();

    for msg in signals {
        let Ok(msg) = msg else { continue };
        let header = msg.header();
        let from = header.sender().map(|s| s.as_str().to_string());
        let mut t = tree.lock().unwrap();
        if t.owner.is_none() || from != t.owner {
            continue;
        }
        let Some(objects) = t.objects.as_mut() else {
            continue;
        };
        let member = header.member().map(|m| m.as_str()).unwrap_or_default();
        let applied = match (header.interface().map(|i| i.as_str()), member) {
            (Some("org.freedesktop.DBus.ObjectManager"), "InterfacesAdded") => msg
                .body()
                .deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
                .map(|(path, ifaces)| {
                    objects.entry(path).or_default().extend(ifaces);
                }),
            (Some("org.freedesktop.DBus.ObjectManager"), "InterfacesRemoved") => msg
                .body()
                .deserialize::<(OwnedObjectPath, Vec<String>)>()
                .map(|(path, ifaces)| {
                    if let Some(o) = objects.get_mut(&path) {
                        for i in &ifaces {
                            o.remove(i);
                        }
                        if o.is_empty() {
                            objects.remove(&path);
                        }
                    }
                }),
            (Some("org.freedesktop.DBus.Properties"), "PropertiesChanged") => {
                let Some(path) = header.path().map(|p| OwnedObjectPath::from(p.to_owned())) else {
                    continue;
                };
                msg.body()
                    .deserialize::<(String, Props, Vec<String>)>()
                    .map(|(iface, set, gone)| {
                        // An interface the copy doesn't have yet is added by
                        // its InterfacesAdded; changes to it come after.
                        if let Some(props) = objects.get_mut(&path).and_then(|o| o.get_mut(&iface))
                        {
                            props.extend(set);
                            for g in &gone {
                                props.remove(g);
                            }
                        }
                    })
            }
            _ => continue,
        };
        drop(t);
        match applied {
            Ok(()) => changed(),
            Err(e) => log::debug!("dbus: {service}: unreadable {member} signal: {e}"),
        }
    }
    Err(zbus::Error::InputOutput(Arc::new(std::io::Error::other(
        "connection closed",
    ))))
}

/// The service is now owned by `owner`: read its objects again (or forget
/// them when nobody owns it).
fn reload(conn: &Connection, service: &str, root: &str, tree: &Mutex<Tree>, owner: Option<String>) {
    // The owner first: signals from it count from now on, and the read
    // below is at least as new as any of them.
    tree.lock().unwrap().owner = owner.clone();
    let objects = match owner {
        Some(_) => match managed_objects(conn, service, root) {
            Ok(o) => Some(o),
            Err(e) => {
                log::warn!("dbus: can't read {service}'s objects: {e}");
                None
            }
        },
        None => None,
    };
    tree.lock().unwrap().objects = objects;
}
