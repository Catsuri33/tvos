//! Wi-Fi through iwd, over the D-Bus system bus.
//!
//! iwd does the radio work: scanning, WPA2/WPA3 handshakes, roaming, and
//! remembering networks (in $STATE_DIRECTORY, /data/iwd). netd:
//!   - turns iwd's objects into `WifiStatus` for the shell (polled every
//!     second: simpler and sturdier than tracking every signal, and fast
//!     enough for a TV);
//!   - forwards the shell's scan / connect / disconnect / forget requests;
//!   - answers iwd's password questions through an agent, with the password
//!     the shell sent for that attempt (held in memory only until the
//!     attempt ends, never logged);
//!   - runs DHCP on the station interface once iwd reports it, like on
//!     Ethernet (`manage_link`). Interfaces iwd runs as an access point
//!     never get a DHCP client.

use crate::{manage_link, Shared};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tvos_ipc::*;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

const IWD: &str = "net.connman.iwd";
const AGENT_PATH: &str = "/tvos/netd/agent";

/// Passwords for connection attempts in progress, by network object path.
type Pending = Arc<Mutex<HashMap<String, String>>>;

struct Ctl {
    conn: Connection,
    pending: Pending,
    /// Failure counter for `WifiError::seq`.
    errors: Mutex<u32>,
}

static CTL: OnceLock<Ctl> = OnceLock::new();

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
            None => Err(AgentError::Canceled("no password from the user for this network".into())),
        }
    }

    fn request_private_key_passphrase(&self, _network: OwnedObjectPath) -> Result<String, AgentError> {
        Err(AgentError::Canceled("enterprise networks are not supported".into()))
    }

    fn request_user_name_and_password(&self, _network: OwnedObjectPath) -> Result<(String, String), AgentError> {
        Err(AgentError::Canceled("enterprise networks are not supported".into()))
    }

    fn request_user_password(&self, _network: OwnedObjectPath, _user: String) -> Result<String, AgentError> {
        Err(AgentError::Canceled("enterprise networks are not supported".into()))
    }

    fn cancel(&self, reason: String) {
        log::info!("wifi: iwd cancelled the request ({reason})");
    }
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn objects(conn: &Connection) -> zbus::Result<Objects> {
    let reply = conn.call_method(Some(IWD), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())?;
    reply.body().deserialize()
}

fn prop_str(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props.get(key).and_then(|v| String::try_from(v.try_clone().ok()?).ok())
}

fn prop_path(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props.get(key).and_then(|v| OwnedObjectPath::try_from(v.try_clone().ok()?).ok()).map(|p| p.to_string())
}

fn prop_bool(props: &HashMap<String, OwnedValue>, key: &str) -> Option<bool> {
    props.get(key).and_then(|v| bool::try_from(&**v).ok())
}

/// The station: iwd's Device that has a Station interface (an access-point
/// device has none). Returns (device path, interface name).
fn station(objs: &Objects) -> Option<(String, String)> {
    let mut v: Vec<(String, String)> = objs
        .iter()
        .filter(|(_, ifs)| ifs.contains_key("net.connman.iwd.Station"))
        .filter_map(|(p, ifs)| Some((p.to_string(), prop_str(ifs.get("net.connman.iwd.Device")?, "Name")?)))
        .collect();
    v.sort();
    v.into_iter().next()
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
fn status(conn: &Connection, objs: &Objects, last_error: Option<WifiError>) -> Option<WifiStatus> {
    let (dev, name) = station(objs)?;
    let st = objs.get(&OwnedObjectPath::try_from(dev.clone()).ok()?)?.get("net.connman.iwd.Station")?;
    let state = prop_str(st, "State").unwrap_or_default();
    let connected = prop_path(st, "ConnectedNetwork");
    let ssid_of = |path: &str| -> Option<String> {
        let p = OwnedObjectPath::try_from(path.to_string()).ok()?;
        prop_str(objs.get(&p)?.get("net.connman.iwd.Network")?, "Name")
    };
    let state = match (state.as_str(), &connected) {
        ("connected" | "roaming", Some(p)) => WifiState::Connected { ssid: ssid_of(p).unwrap_or_default() },
        ("connecting", Some(p)) => WifiState::Connecting { ssid: ssid_of(p).unwrap_or_default() },
        ("connecting", None) => WifiState::Connecting { ssid: String::new() },
        ("disconnecting", _) => WifiState::Disconnecting,
        _ => WifiState::Disconnected,
    };
    // GetOrderedNetworks: (network path, signal in 100 * dBm), strongest first.
    let ordered: Vec<(OwnedObjectPath, i16)> = conn
        .call_method(Some(IWD), dev.as_str(), Some("net.connman.iwd.Station"), "GetOrderedNetworks", &())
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
    Some(WifiStatus { device: name, state, scanning: prop_bool(st, "Scanning").unwrap_or(false), networks, last_error })
}

/// Wi-Fi forever: wait for iwd, register the agent, then keep the status
/// fresh and start DHCP on station interfaces as they appear.
pub fn run(shared: Shared) {
    let pending: Pending = Arc::default();
    let conn = loop {
        match Connection::system() {
            Ok(c) => break c,
            Err(e) => {
                log::debug!("wifi: no system bus yet ({e})");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };
    if let Err(e) = conn.object_server().at(AGENT_PATH, Agent { pending: pending.clone() }) {
        return log::error!("wifi: cannot serve the agent: {e}");
    }
    let _ = CTL.set(Ctl { conn: conn.clone(), pending, errors: Mutex::new(0) });
    let mut agent_registered = false;
    let mut managed: HashSet<String> = HashSet::new();
    let mut announced = false;
    let mut in_range: Vec<String> = Vec::new();
    loop {
        match objects(&conn) {
            Ok(objs) => {
                if !agent_registered {
                    let path = ObjectPath::try_from(AGENT_PATH).unwrap();
                    match conn.call_method(Some(IWD), "/net/connman/iwd", Some("net.connman.iwd.AgentManager"), "RegisterAgent", &(path,)) {
                        Ok(_) => {
                            log::info!("wifi: connected to iwd");
                            agent_registered = true;
                        }
                        Err(e) => log::warn!("wifi: cannot register the agent: {e}"),
                    }
                }
                let last_error = shared.lock().unwrap().status.wifi.as_ref().and_then(|w| w.last_error.clone());
                let st = status(&conn, &objs, last_error);
                if let Some(s) = &st {
                    if !announced {
                        log::info!("wifi: {} is a station; {} networks in range", s.device, s.networks.len());
                        announced = true;
                    }
                    let names: Vec<String> = s.networks.iter().map(|n| n.ssid.clone()).collect();
                    if names != in_range {
                        log::info!("wifi: in range: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
                        in_range = names;
                    }
                    if managed.insert(s.device.clone()) {
                        let (name, shared) = (s.device.clone(), shared.clone());
                        std::thread::spawn(move || manage_link(name, LinkKind::Wifi, shared));
                    }
                }
                shared.lock().unwrap().set_wifi(st);
            }
            Err(e) => {
                // iwd not running (yet, or restarting): no Wi-Fi to show.
                if agent_registered {
                    log::warn!("wifi: lost iwd ({e})");
                }
                agent_registered = false;
                shared.lock().unwrap().set_wifi(None);
            }
        }
        std::thread::sleep(Duration::from_secs(1));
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
    let mut st = shared.lock().unwrap();
    if let Some(mut w) = st.status.wifi.clone() {
        w.last_error = Some(WifiError { ssid: ssid.into(), message, seq });
        st.set_wifi(Some(w));
    }
}

/// What a failed Network.Connect means for the user.
fn connect_error(e: &zbus::Error, had_password: bool) -> String {
    let name = match e {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        other => return other.to_string(),
    };
    match name.as_str() {
        "net.connman.iwd.Failed" if had_password => "Couldn't connect. Check the password.".into(),
        "net.connman.iwd.Failed" => "Couldn't connect.".into(),
        "net.connman.iwd.Aborted" | "net.connman.iwd.Agent.Error.Canceled" => "The password is needed again.".into(),
        "net.connman.iwd.NotSupported" => "This kind of network isn't supported.".into(),
        "net.connman.iwd.InProgress" => "Already connecting.".into(),
        "net.connman.iwd.Busy" => "Wi-Fi is busy; try again in a moment.".into(),
        other => format!("Couldn't connect ({other})."),
    }
}

/// A request from the shell. Connect only starts the attempt; its outcome
/// shows up in the status.
pub fn command(shared: &Shared, req: NetRequest) -> Result<(), String> {
    let ctl = CTL.get().ok_or("Wi-Fi isn't available (iwd isn't running)")?;
    let objs = objects(&ctl.conn).map_err(|e| format!("Wi-Fi isn't available: {e}"))?;
    let (dev, _) = station(&objs).ok_or("No Wi-Fi adapter")?;
    let network_path = |ssid: &str| -> Option<String> {
        objs.iter()
            .filter_map(|(p, ifs)| Some((p, ifs.get("net.connman.iwd.Network")?)))
            .find(|(_, n)| prop_str(n, "Name").as_deref() == Some(ssid) && prop_path(n, "Device").as_deref() == Some(dev.as_str()))
            .map(|(p, _)| p.to_string())
    };
    let call = |path: &str, iface: &str, method: &str| -> Result<(), String> {
        ctl.conn.call_method(Some(IWD), path, Some(iface), method, &()).map(|_| ()).map_err(|e| e.to_string())
    };
    match req {
        NetRequest::WifiScan => match call(&dev, "net.connman.iwd.Station", "Scan") {
            // Already scanning is as good as starting one.
            Err(e) if e.contains("InProgress") || e.contains("Busy") => Ok(()),
            r => r,
        },
        NetRequest::WifiDisconnect => call(&dev, "net.connman.iwd.Station", "Disconnect"),
        NetRequest::WifiForget { ssid } => {
            let known = objs
                .iter()
                .filter_map(|(p, ifs)| Some((p, ifs.get("net.connman.iwd.KnownNetwork")?)))
                .find(|(_, k)| prop_str(k, "Name").as_deref() == Some(ssid.as_str()))
                .map(|(p, _)| p.to_string())
                .ok_or_else(|| format!("{ssid} isn't saved"))?;
            log::info!("wifi: forgetting {ssid}");
            call(&known, "net.connman.iwd.KnownNetwork", "Forget")
        }
        NetRequest::WifiConnect { ssid, passphrase } => {
            let path = network_path(&ssid).ok_or_else(|| format!("{ssid} is out of range"))?;
            let had_password = passphrase.is_some();
            if let Some(p) = passphrase {
                ctl.pending.lock().unwrap().insert(path.clone(), p);
            }
            log::info!("wifi: connecting to {ssid}");
            let (conn, pending, shared) = (ctl.conn.clone(), ctl.pending.clone(), shared.clone());
            // Connect blocks until associated or failed: in its own thread.
            std::thread::spawn(move || {
                let r = conn.call_method(Some(IWD), path.as_str(), Some("net.connman.iwd.Network"), "Connect", &());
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
