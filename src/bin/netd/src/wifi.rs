//! Wi-Fi through iwd, over the D-Bus system bus.
//!
//! iwd does the radio work: scanning, WPA2/WPA3 handshakes, roaming, and
//! remembering networks (in $STATE_DIRECTORY, /data/iwd). netd:
//!   - turns iwd's objects into `WifiStatus` for the shell, as they change:
//!     a `Follower` keeps a copy current from iwd's signals, and the loop
//!     sleeps until one comes or the settings file changes. iwd has no
//!     signal property on its networks: their order and strength come from
//!     `GetOrderedNetworks`, asked again on each change (a scan ending is
//!     one);
//!   - forwards the shell's scan / connect / disconnect / forget requests;
//!   - answers iwd's password questions through an agent, with the password
//!     the shell sent for that attempt (held in memory only until the
//!     attempt ends, never logged);
//!   - runs DHCP on the station interface once iwd reports it, like on
//!     Ethernet (`manage_link`, through `links::adopt_wifi`). Interfaces
//!     iwd runs as an access point never get a DHCP client. When the
//!     station joins another network, the link drops its lease and runs
//!     DHCP again (`links::rejoin`): carrier alone can't tell, iwd may
//!     switch networks faster than the link reports it down;
//!   - registers its agent again whenever iwd's bus name changes (iwd
//!     restarted, however fast);
//!   - keeps the radio on or off as the `wifi_enabled` setting says (iwd
//!     doesn't remember it, so it is applied whenever iwd or the setting
//!     changes).

use crate::{links, Shared};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use matte_dbus::{bus_owner, prop, Follower, Objects, Props, SystemBus};
use matte_ipc::*;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

const IWD: &str = "net.connman.iwd";
const AGENT_PATH: &str = "/matte/netd/agent";

/// Passwords for connection attempts in progress, by network object path.
type Pending = Arc<Mutex<HashMap<String, String>>>;

struct Ctl {
    /// The system bus; reconnected (and the agent exported again) after a
    /// D-Bus restart.
    bus: SystemBus,
    pending: Pending,
    /// Failure counter for `WifiError::seq`.
    errors: Mutex<u32>,
}

static CTL: OnceLock<Ctl> = OnceLock::new();
/// iwd's objects, kept current from its signals.
static IWD_OBJECTS: OnceLock<Follower> = OnceLock::new();
/// Wakes the Wi-Fi loop.
static WAKE: LazyLock<Wake> = LazyLock::new(Wake::new);

fn wake() {
    WAKE.wake();
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "net.connman.iwd.Agent.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Canceled(String),
}

struct Agent {
    pending: Pending,
}

#[zbus::interface(name = "net.connman.iwd.Agent")]
impl Agent {
    fn release(&self) {}

    fn request_passphrase(&self, network: OwnedObjectPath) -> Result<String, AgentError> {
        match self.pending.lock().unwrap().get(network.as_str()) {
            Some(p) => Ok(p.clone()),
            // Not an attempt the user started with a password (a saved
            // network whose password changed): the shell will ask.
            None => Err(AgentError::Canceled(
                "no password from the user for this network".into(),
            )),
        }
    }

    fn request_private_key_passphrase(
        &self,
        _network: OwnedObjectPath,
    ) -> Result<String, AgentError> {
        Err(AgentError::Canceled(
            "enterprise networks are not supported".into(),
        ))
    }

    fn request_user_name_and_password(
        &self,
        _network: OwnedObjectPath,
    ) -> Result<(String, String), AgentError> {
        Err(AgentError::Canceled(
            "enterprise networks are not supported".into(),
        ))
    }

    fn request_user_password(
        &self,
        _network: OwnedObjectPath,
        _user: String,
    ) -> Result<String, AgentError> {
        Err(AgentError::Canceled(
            "enterprise networks are not supported".into(),
        ))
    }

    fn cancel(&self, reason: String) {
        log::info!("wifi: iwd cancelled the request ({reason})");
    }
}

fn objects() -> Option<Objects> {
    IWD_OBJECTS.get()?.objects()
}

fn prop_str(props: &Props, key: &str) -> Option<String> {
    prop(props, key)
}

fn prop_path(props: &Props, key: &str) -> Option<String> {
    prop::<OwnedObjectPath>(props, key).map(|p| p.to_string())
}

fn prop_bool(props: &Props, key: &str) -> Option<bool> {
    prop(props, key)
}

/// The station: iwd's Device in station mode (an access point's is in "ap"
/// mode). It keeps its mode while powered off, when it has no Station
/// interface. Returns (device path, interface name, powered).
fn station(objs: &Objects) -> Option<(String, String, bool)> {
    let mut v: Vec<(String, String, bool)> = objs
        .iter()
        .filter_map(|(p, ifs)| {
            let d = ifs.get("net.connman.iwd.Device")?;
            let station = ifs.contains_key("net.connman.iwd.Station")
                || prop_str(d, "Mode").as_deref() == Some("station");
            station.then(|| {
                Some((
                    p.to_string(),
                    prop_str(d, "Name")?,
                    prop_bool(d, "Powered").unwrap_or(false),
                ))
            })?
        })
        .collect();
    v.sort();
    v.into_iter().next()
}

/// The station's ConnectedNetwork (set while connecting, too).
fn connected_network(objs: &Objects, dev: &str) -> Option<String> {
    let st = objs
        .get(&OwnedObjectPath::try_from(dev.to_string()).ok()?)?
        .get("net.connman.iwd.Station")?;
    prop_path(st, "ConnectedNetwork")
}

fn security(kind: &str) -> WifiSecurity {
    match kind {
        "open" => WifiSecurity::Open,
        "psk" => WifiSecurity::Psk,
        "wep" => WifiSecurity::Wep,
        _ => WifiSecurity::Enterprise,
    }
}

/// Build the shell's view from iwd's objects and the station's ordered list.
/// The station's view; `last_error` is filled in by `State::set_wifi`.
fn status(conn: &Connection, objs: &Objects) -> Option<WifiStatus> {
    let (dev, name, powered) = station(objs)?;
    let off = WifiStatus {
        device: name.clone(),
        enabled: false,
        state: WifiState::Disconnected,
        scanning: false,
        networks: vec![],
        last_error: None,
    };
    if !powered {
        return Some(off);
    }
    // Powered but not a station yet (just switched on): nothing in range.
    let Some(st) = objs
        .get(&OwnedObjectPath::try_from(dev.clone()).ok()?)?
        .get("net.connman.iwd.Station")
    else {
        return Some(WifiStatus {
            enabled: true,
            ..off
        });
    };
    let state = prop_str(st, "State").unwrap_or_default();
    let connected = prop_path(st, "ConnectedNetwork");
    let ssid_of = |path: &str| -> Option<String> {
        let p = OwnedObjectPath::try_from(path.to_string()).ok()?;
        prop_str(objs.get(&p)?.get("net.connman.iwd.Network")?, "Name")
    };
    let state = match (state.as_str(), &connected) {
        ("connected" | "roaming", Some(p)) => WifiState::Connected {
            ssid: ssid_of(p).unwrap_or_default(),
        },
        ("connecting", Some(p)) => WifiState::Connecting {
            ssid: ssid_of(p).unwrap_or_default(),
        },
        ("connecting", None) => WifiState::Connecting {
            ssid: String::new(),
        },
        ("disconnecting", _) => WifiState::Disconnecting,
        _ => WifiState::Disconnected,
    };
    // GetOrderedNetworks: (network path, signal in 100 * dBm), strongest first.
    let ordered: Vec<(OwnedObjectPath, i16)> = conn
        .call_method(
            Some(IWD),
            dev.as_str(),
            Some("net.connman.iwd.Station"),
            "GetOrderedNetworks",
            &(),
        )
        .and_then(|r| r.body().deserialize())
        .unwrap_or_default();
    let mut seen = HashSet::new();
    let networks = ordered
        .into_iter()
        .filter_map(|(path, signal)| {
            let n = objs.get(&path)?.get("net.connman.iwd.Network")?;
            let ssid = prop_str(n, "Name")?;
            if !seen.insert(ssid.clone()) {
                return None;
            }
            Some(WifiNetwork {
                security: security(&prop_str(n, "Type").unwrap_or_default()),
                signal_dbm: signal / 100,
                known: prop_path(n, "KnownNetwork").is_some(),
                connected: prop_bool(n, "Connected").unwrap_or(false),
                ssid,
            })
        })
        .collect();
    Some(WifiStatus {
        device: name,
        enabled: true,
        state,
        scanning: prop_bool(st, "Scanning").unwrap_or(false),
        networks,
        last_error: None,
    })
}

/// Wi-Fi forever: wait for iwd, register the agent, then keep the status
/// fresh and start DHCP on station interfaces as they appear.
pub fn run(shared: Shared) {
    let pending: Pending = Arc::default();
    let agent_pending = pending.clone();
    let bus = SystemBus::new(move |b| {
        b.object_server()
            .at(
                AGENT_PATH,
                Agent {
                    pending: agent_pending.clone(),
                },
            )
            .map(|_| ())
    });
    let ctl = CTL.get_or_init(|| Ctl {
        bus,
        pending,
        errors: Mutex::new(0),
    });
    // iwd's unique bus name and ours when the agent was registered.
    let mut agent_owner: Option<(String, String)> = None;
    // The network the station is (or was last) on: (interface, network path).
    let mut joined: Option<(String, String)> = None;
    let mut announced = false;
    let mut in_range: Vec<String> = Vec::new();
    let mut settings = matte_settings::Reader::watched(wake);
    IWD_OBJECTS.get_or_init(|| Follower::start(&ctl.bus, IWD, "/", wake));
    loop {
        let conn = ctl.bus.wait();
        match objects() {
            Some(objs) => {
                // The radio as the setting says.
                let want = settings.get().wifi_enabled;
                if let Some((dev, name, powered)) = station(&objs) {
                    if powered != want {
                        let set = conn.call_method(
                            Some(IWD),
                            dev.as_str(),
                            Some("org.freedesktop.DBus.Properties"),
                            "Set",
                            &(
                                "net.connman.iwd.Device",
                                "Powered",
                                zbus::zvariant::Value::from(want),
                            ),
                        );
                        match set {
                            Ok(_) => log::info!("wifi: {name} {}", if want { "on" } else { "off" }),
                            Err(e) => log::warn!(
                                "wifi: can't turn {name} {}: {e}",
                                if want { "on" } else { "off" }
                            ),
                        }
                    }
                }
                if let Some(owner) =
                    bus_owner(&conn, IWD).filter(|o| agent_owner.as_ref() != Some(o))
                {
                    let path = ObjectPath::try_from(AGENT_PATH).unwrap();
                    match conn.call_method(
                        Some(IWD),
                        "/net/connman/iwd",
                        Some("net.connman.iwd.AgentManager"),
                        "RegisterAgent",
                        &(path,),
                    ) {
                        Ok(_) => {
                            if agent_owner.as_ref().is_some_and(|(i, _)| *i != owner.0) {
                                log::info!("wifi: iwd restarted; agent registered again");
                            } else {
                                log::info!("wifi: connected to iwd");
                            }
                            agent_owner = Some(owner);
                        }
                        Err(e) => log::warn!("wifi: cannot register the agent: {e}"),
                    }
                }
                // Another network than the last one: the lease from there
                // isn't valid here.
                if let Some((name, net)) = station(&objs)
                    .and_then(|(dev, name, _)| Some((name, connected_network(&objs, &dev)?)))
                {
                    if joined
                        .as_ref()
                        .is_some_and(|(n, old)| *n == name && *old != net)
                    {
                        log::info!("wifi: {name} changed networks");
                        links::rejoin(&name);
                    }
                    joined = Some((name, net));
                }
                let st = status(&conn, &objs);
                if let Some(s) = &st {
                    if !announced {
                        log::info!(
                            "wifi: {} is a station; {} networks in range",
                            s.device,
                            s.networks.len()
                        );
                        announced = true;
                    }
                    // By name: signal changes reorder the list all the time.
                    let mut names: Vec<String> =
                        s.networks.iter().map(|n| n.ssid.clone()).collect();
                    names.sort();
                    if names != in_range {
                        log::info!(
                            "wifi: in range: {}",
                            if names.is_empty() {
                                "none".into()
                            } else {
                                names.join(", ")
                            }
                        );
                        in_range = names;
                    }
                    links::adopt_wifi(&s.device);
                }
                shared.lock().unwrap().set_wifi(st);
            }
            None => {
                // iwd not running (yet, or restarting), or the bus itself
                // went away: no Wi-Fi to show. A new connection registers
                // the agent again.
                if agent_owner.take().is_some() {
                    log::warn!("wifi: lost iwd");
                }
                shared.lock().unwrap().set_wifi(None);
            }
        }
        WAKE.wait(None);
    }
}

fn record_error(shared: &Shared, ssid: &str, message: String) {
    let Some(ctl) = CTL.get() else { return };
    let seq = {
        let mut n = ctl.errors.lock().unwrap();
        *n += 1;
        *n
    };
    log::warn!("wifi: {ssid}: {message}");
    shared.lock().unwrap().set_wifi_error(WifiError {
        ssid: ssid.into(),
        message,
        seq,
    });
}

/// What a failed Network.Connect means for the user. A failure with no
/// plain words of its own shows its reason only with error details on
/// (decision 0062); `record_error` logs it whole.
fn connect_error(e: &zbus::Error, had_password: bool) -> String {
    let name = match e {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        other => return format!("Couldn't connect{}.", matte_settings::why(other)),
    };
    match name.as_str() {
        "net.connman.iwd.Failed" if had_password => "Couldn't connect. Check the password.".into(),
        "net.connman.iwd.Failed" => "Couldn't connect.".into(),
        "net.connman.iwd.Aborted" | "net.connman.iwd.Agent.Error.Canceled" => {
            "The password is needed again.".into()
        }
        "net.connman.iwd.NotSupported" => "This kind of network isn't supported.".into(),
        "net.connman.iwd.InProgress" => "Already connecting.".into(),
        "net.connman.iwd.Busy" => "Wi-Fi is busy; try again in a moment.".into(),
        other => format!("Couldn't connect{}.", matte_settings::why(other)),
    }
}

/// A request from the shell. Connect only starts the attempt; its outcome
/// shows up in the status.
pub fn command(shared: &Shared, req: NetRequest) -> Result<(), String> {
    let ctl = CTL
        .get()
        .ok_or("Wi-Fi isn't available (iwd isn't running)")?;
    let conn = ctl
        .bus
        .get()
        .ok_or("Wi-Fi isn't available (no system bus)")?;
    let objs = objects().ok_or("Wi-Fi isn't available (iwd isn't running)")?;
    let (dev, _, powered) = station(&objs).ok_or("No Wi-Fi adapter")?;
    if !powered {
        return Err("Wi-Fi is off".into());
    }
    let network_path = |ssid: &str| -> Option<String> {
        objs.iter()
            .filter_map(|(p, ifs)| Some((p, ifs.get("net.connman.iwd.Network")?)))
            .find(|(_, n)| {
                prop_str(n, "Name").as_deref() == Some(ssid)
                    && prop_path(n, "Device").as_deref() == Some(dev.as_str())
            })
            .map(|(p, _)| p.to_string())
    };
    let call = |path: &str, iface: &str, method: &str| -> Result<(), String> {
        conn.call_method(Some(IWD), path, Some(iface), method, &())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    // iwd's own words are for the log, and the screen with error details on.
    let plain = |r: Result<(), String>| {
        r.map_err(|e| {
            log::warn!("wifi: {e}");
            matte_settings::failure("Wi-Fi couldn't do that", e)
        })
    };
    match req {
        NetRequest::WifiScan => plain(match call(&dev, "net.connman.iwd.Station", "Scan") {
            // Already scanning is as good as starting one.
            Err(e) if e.contains("InProgress") || e.contains("Busy") => Ok(()),
            r => r,
        }),
        NetRequest::WifiDisconnect => plain(call(&dev, "net.connman.iwd.Station", "Disconnect")),
        NetRequest::WifiForget { ssid } => {
            let known = objs
                .iter()
                .filter_map(|(p, ifs)| Some((p, ifs.get("net.connman.iwd.KnownNetwork")?)))
                .find(|(_, k)| prop_str(k, "Name").as_deref() == Some(ssid.as_str()))
                .map(|(p, _)| p.to_string())
                .ok_or_else(|| format!("{ssid} isn't saved"))?;
            log::info!("wifi: forgetting {ssid}");
            plain(call(&known, "net.connman.iwd.KnownNetwork", "Forget"))
        }
        NetRequest::WifiConnect { ssid, passphrase } => {
            let path = network_path(&ssid).ok_or_else(|| format!("{ssid} is out of range"))?;
            let had_password = passphrase.is_some();
            if let Some(p) = passphrase {
                ctl.pending.lock().unwrap().insert(path.clone(), p);
            }
            log::info!("wifi: connecting to {ssid}");
            let (conn, pending, shared) = (conn.clone(), ctl.pending.clone(), shared.clone());
            // Connect blocks until associated or failed: in its own thread.
            std::thread::spawn(move || {
                let r = conn.call_method(
                    Some(IWD),
                    path.as_str(),
                    Some("net.connman.iwd.Network"),
                    "Connect",
                    &(),
                );
                pending.lock().unwrap().remove(&path);
                match r {
                    Ok(_) => log::info!("wifi: connected to {ssid}"),
                    Err(e) => record_error(&shared, &ssid, connect_error(&e, had_password)),
                }
            });
            Ok(())
        }
        _ => Ok(()),
    }
}
