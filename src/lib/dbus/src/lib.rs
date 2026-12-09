//! The system bus, for the services that talk to iwd (netd), BlueZ (btd)
//! and bluez-alsa (audiod).
//!
//! `SystemBus` keeps one connection and opens a new one after a transport
//! error, so a D-Bus restart (init restarts it like any service) is
//! survived: whatever a service exported on the old connection (its
//! agents) is exported again by its `on_connect` callback. Object
//! properties come as `OwnedValue`s; `prop` converts them.

use std::collections::HashMap;
use std::sync::Mutex;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

mod follow;
pub use follow::Follower;
pub use zbus;

/// One interface's properties.
pub type Props = HashMap<String, OwnedValue>;
/// What `GetManagedObjects` returns: object path → interface → properties.
pub type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

/// A property converted to `T`, if present and of that type.
pub fn prop<T: TryFrom<OwnedValue>>(props: &Props, key: &str) -> Option<T> {
    props
        .get(key)
        .and_then(|v| T::try_from(v.try_clone().ok()?).ok())
}

/// A string array property (empty if absent).
pub fn prop_strings(props: &Props, key: &str) -> Vec<String> {
    prop(props, key).unwrap_or_default()
}

/// `org.freedesktop.DBus.ObjectManager.GetManagedObjects` of `service` at `path`.
pub fn managed_objects(bus: &Connection, service: &str, path: &str) -> zbus::Result<Objects> {
    bus.call_method(
        Some(service),
        path,
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    )?
    .body()
    .deserialize()
}

/// One property of one object, through `org.freedesktop.DBus.Properties.Get`.
pub fn get_prop<T: TryFrom<OwnedValue>>(
    bus: &Connection,
    service: &str,
    path: &str,
    iface: &str,
    name: &str,
) -> Option<T> {
    let v: OwnedValue = bus
        .call_method(
            Some(service),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(iface, name),
        )
        .ok()?
        .body()
        .deserialize()
        .ok()?;
    T::try_from(v).ok()
}

/// The unique bus name (":1.42") that currently owns `service`, or `None`
/// while nobody does. A service that restarts gets a new one, which tells
/// its clients to register their agents again even when the restart was
/// faster than their polling.
pub fn name_owner(bus: &Connection, service: &str) -> zbus::Result<Option<String>> {
    match bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetNameOwner",
        &(service,),
    ) {
        Ok(r) => Ok(Some(r.body().deserialize::<String>()?)),
        // org.freedesktop.DBus.Error.NameHasNoOwner
        Err(zbus::Error::MethodError(..) | zbus::Error::FDO(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `service`'s owner and our own unique name on `bus`: an agent registered
/// with `service` is still registered as long as this pair is the same.
pub fn bus_owner(bus: &Connection, service: &str) -> Option<(String, String)> {
    let owner = name_owner(bus, service).ok()??;
    Some((owner, bus.unique_name()?.to_string()))
}

/// Where the system bus listens: `DBUS_SYSTEM_BUS_ADDRESS`'s path, or the
/// standard one.
fn system_bus_socket() -> std::path::PathBuf {
    std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
        .ok()
        .and_then(|a| {
            a.split(';').find_map(|t| {
                t.strip_prefix("unix:path=")
                    .map(|p| p.split(',').next().unwrap_or(p).to_string())
            })
        })
        .unwrap_or_else(|| "/run/dbus/system_bus_socket".into())
        .into()
}

/// The connection itself failed (the bus went away), as opposed to the
/// call being refused or the service being absent.
pub fn is_disconnect(e: &zbus::Error) -> bool {
    !matches!(e, zbus::Error::MethodError(..) | zbus::Error::FDO(_))
}

type OnConnect = Box<dyn Fn(&Connection) -> zbus::Result<()> + Send + Sync>;

/// The system bus, reconnected on demand.
pub struct SystemBus {
    conn: Mutex<Option<Connection>>,
    on_connect: OnConnect,
}

impl SystemBus {
    /// `on_connect` runs on every new connection (export agent objects
    /// there); a failure there drops the connection and retries later.
    pub fn new(
        on_connect: impl Fn(&Connection) -> zbus::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            conn: Mutex::new(None),
            on_connect: Box::new(on_connect),
        }
    }

    /// The current connection, opening one if needed (`None` while the
    /// bus isn't there).
    pub fn get(&self) -> Option<Connection> {
        let mut c = self.conn.lock().unwrap();
        if c.is_none() {
            match Connection::system() {
                Ok(new) => match (self.on_connect)(&new) {
                    Ok(()) => *c = Some(new),
                    Err(e) => log::warn!("dbus: connected, but setting up failed: {e}"),
                },
                Err(e) => log::debug!("dbus: no system bus yet ({e})"),
            }
        }
        c.clone()
    }

    /// Wait until the bus is there: asleep until dbus-daemon makes its
    /// socket, then, if it isn't answering yet, a second at a time.
    pub fn wait(&self) -> Connection {
        loop {
            if let Some(c) = self.get() {
                return c;
            }
            let socket = system_bus_socket();
            if socket.exists() {
                std::thread::sleep(std::time::Duration::from_secs(1));
            } else {
                matte_watch::wait_for(&socket, None);
            }
        }
    }

    /// Drop the connection (it broke): the next `get` opens a new one.
    pub fn reset(&self) {
        *self.conn.lock().unwrap() = None;
    }

    /// After a failed call: if the connection itself broke, drop it so the
    /// next `get` opens a new one. Returns whether it did.
    pub fn check(&self, e: &zbus::Error) -> bool {
        if is_disconnect(e) {
            log::warn!("dbus: connection lost ({e}); reconnecting");
            *self.conn.lock().unwrap() = None;
            true
        } else {
            false
        }
    }
}
