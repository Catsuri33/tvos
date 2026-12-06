//! tvos-btd: Bluetooth, through BlueZ over the D-Bus system bus.
//!
//! bluetoothd does the radio work: discovery, pairing and bonding (keys in
//! /data/bluetooth), and the profiles: game controllers, keyboards and
//! remotes become input devices (HID over BR/EDR through the kernel's HIDP,
//! HID over GATT through uhid) that the shell reads like USB ones, and
//! headphones get A2DP from bluez-alsa (audiod lists them as outputs).
//! btd:
//!   - turns BlueZ's objects into `BtStatus` for the shell, as they change:
//!     a `Follower` keeps a copy current from BlueZ's signals, and the loop
//!     sleeps until a signal, a request, the agent, the settings file or its
//!     next deadline (the scan lease, an Auto connect retry) wakes it;
//!   - forwards the shell's scan / pair / connect / disconnect / forget
//!     requests; a pair also connects the device;
//!   - switches off, on each connection, the profiles a device's page
//!     turned off (`bt_profiles_off`: audio, calls, remote control);
//!   - applies each paired device's Auto connect setting
//!     (`bt_auto_connect_off`): on, the device is trusted (it may connect
//!     by itself) and btd connects headphones and speakers when they come
//!     in range (`AUTO_RETRY`); off, it connects only when the user asks,
//!     and a connection it makes by itself is refused or dropped;
//!   - answers BlueZ's pairing questions through an agent: only for
//!     pairings the user started from the TV; a code to type on a keyboard
//!     goes to the shell (`BtStatus::prompt`);
//!   - stops a scan the shell stopped renewing (`SCAN_LEASE`);
//!   - keeps the adapter on or off as the `bluetooth_enabled` setting says
//!     (at boot, and as soon as the shell writes a change).
//!
//! Without `--manage` (a development PC) it only reports: no agent, no
//! power on or off, requests refused, so the host's Bluetooth is left alone.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tvos_dbus::{
    bus_owner, get_prop, managed_objects, prop, prop_strings, Follower, Objects, Props, SystemBus,
};
use tvos_ipc::*;
use zbus::blocking::Connection as Bus;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

const BLUEZ: &str = "org.bluez";
const AGENT_PATH: &str = "/tvos/btd/agent";
/// A scan stops this long after the shell last asked for it.
const SCAN_LEASE: Duration = Duration::from_secs(120);
/// How often btd tries to connect paired headphones and speakers with
/// Auto connect on that aren't connected (each try pages the device: a few
/// seconds of the radio when it isn't there).
const AUTO_RETRY: Duration = Duration::from_secs(60);
/// A2DP sink: the device plays sound sent to it.
const A2DP_SINK: &str = "0000110b-0000-1000-8000-00805f9b34fb";

#[derive(Default)]
struct State {
    status: BtStatus,
    publisher: Publisher,
    /// Devices the user asked to pair (object paths): the agent answers
    /// for these only.
    pairing: HashSet<String>,
    /// Devices being paired or connected (addresses), shown as busy.
    busy: HashSet<String>,
    prompt: Option<BtPrompt>,
    last_error: Option<BtError>,
    errors: u32,
    scan_until: Option<Instant>,
    /// Devices the user connected (or paired) from the TV (addresses):
    /// allowed to connect although Auto connect is off, until they
    /// disconnect.
    manual: HashSet<String>,
    /// Devices the user disconnected: btd doesn't connect them by itself
    /// until they have connected again. The flag: seen disconnected since
    /// (BlueZ takes a moment to say so; until then "connected" is still the
    /// old connection).
    held_off: HashMap<String, bool>,
    /// An automatic connection attempt is running.
    auto_trying: bool,
}

impl State {
    fn set_status(&mut self, s: BtStatus) {
        if self.status != s {
            self.status = s;
            self.publisher
                .publish(&BtResponse::Status(self.status.clone()));
        }
    }

    fn error(&mut self, address: &str, name: &str, message: String) {
        log::warn!("bt: {name} ({address}): {message}");
        self.errors += 1;
        self.last_error = Some(BtError {
            address: address.into(),
            name: name.into(),
            message,
            seq: self.errors,
        });
    }
}

type Shared = Arc<Mutex<State>>;
/// The system bus; reconnected (and the agent exported again) after a
/// D-Bus restart.
static BUS: OnceLock<SystemBus> = OnceLock::new();
static MANAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// BlueZ's objects, kept current from its signals.
static BLUEZ_OBJECTS: OnceLock<Follower> = OnceLock::new();
/// Wakes the main loop: something the status shows may have changed.
static WAKE: LazyLock<Wake> = LazyLock::new(Wake::new);

fn wake() {
    WAKE.wake();
}

fn managing() -> bool {
    MANAGE.load(std::sync::atomic::Ordering::Relaxed)
}

fn bus() -> Option<Bus> {
    BUS.get()?.get()
}

fn objects(bus: &Bus) -> zbus::Result<Objects> {
    managed_objects(bus, BLUEZ, "/")
}

fn device_prop<T: TryFrom<zbus::zvariant::OwnedValue>>(
    bus: &Bus,
    device: &OwnedObjectPath,
    name: &str,
) -> Option<T> {
    get_prop(bus, BLUEZ, device.as_str(), "org.bluez.Device1", name)
}

/// What a device is, from BlueZ's icon name (from its class of device or
/// its LE appearance) and its name as a last resort.
pub fn kind(icon: &str, appearance: Option<u16>, name: &str) -> BtDeviceKind {
    // LE appearance (category in bits 15..6): 0x0180.. remote controls;
    // 0x03C0.. HID: 0x03C1 keyboard, 0x03C2 mouse, 0x03C3 joystick,
    // 0x03C4 gamepad.
    match appearance {
        Some(0x0180..=0x01BF) => return BtDeviceKind::Remote,
        Some(0x03C3 | 0x03C4) => return BtDeviceKind::Controller,
        Some(0x03C1) => return BtDeviceKind::Keyboard,
        Some(0x03C2) => return BtDeviceKind::Mouse,
        _ => {}
    }
    match icon {
        "input-gaming" => BtDeviceKind::Controller,
        "audio-headset" | "audio-headphones" => BtDeviceKind::Headphones,
        "audio-card" => BtDeviceKind::Speaker,
        "input-keyboard" => BtDeviceKind::Keyboard,
        "input-mouse" | "input-tablet" => BtDeviceKind::Mouse,
        "phone" => BtDeviceKind::Phone,
        "computer" => BtDeviceKind::Computer,
        _ => {
            let n = name.to_lowercase();
            if ["controller", "gamepad", "joy-con", "dualsense", "dualshock"]
                .iter()
                .any(|w| n.contains(w))
            {
                BtDeviceKind::Controller
            } else if n.contains("remote") {
                BtDeviceKind::Remote
            } else {
                BtDeviceKind::Other
            }
        }
    }
}

/// Paired devices first, by name; then the others, strongest first.
pub fn sort_devices(devices: &mut [BtDevice]) {
    devices.sort_by(|a, b| {
        b.paired
            .cmp(&a.paired)
            .then_with(|| {
                if a.paired {
                    a.name.to_lowercase().cmp(&b.name.to_lowercase())
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| b.rssi.unwrap_or(i16::MIN).cmp(&a.rssi.unwrap_or(i16::MIN)))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// The first adapter (hci0 on every box with one).
fn adapter(objs: &Objects) -> Option<(String, &Props)> {
    let mut v: Vec<(String, &Props)> = objs
        .iter()
        .filter_map(|(p, ifs)| Some((p.to_string(), ifs.get("org.bluez.Adapter1")?)))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().next()
}

fn status(objs: &Objects, st: &State) -> BtStatus {
    let Some((apath, a)) = adapter(objs) else {
        return BtStatus {
            last_error: st.last_error.clone(),
            ..Default::default()
        };
    };
    let mut devices: Vec<BtDevice> = objs
        .iter()
        .filter(|(p, _)| p.as_str().starts_with(&format!("{apath}/")))
        .filter_map(|(_, ifs)| {
            let d = ifs.get("org.bluez.Device1")?;
            let address: String = prop(d, "Address")?;
            let paired = prop(d, "Paired").unwrap_or(false);
            // Devices found by a scan that don't say their name aren't
            // worth listing: the user can't tell what they are.
            let name: Option<String> = prop(d, "Name");
            let name = match name {
                Some(n) if !n.trim().is_empty() => prop(d, "Alias").unwrap_or(n),
                _ if paired => prop(d, "Alias").unwrap_or_else(|| address.clone()),
                _ => return None,
            };
            let icon: String = prop(d, "Icon").unwrap_or_default();
            let uuids = prop_strings(d, "UUIDs");
            let audio = uuids.iter().any(|u| u == A2DP_SINK);
            // Nothing says what it is, but it plays sound: a speaker.
            let kind = match kind(&icon, prop(d, "Appearance"), &name) {
                BtDeviceKind::Other if audio => BtDeviceKind::Speaker,
                k => k,
            };
            Some(BtDevice {
                kind,
                paired,
                connected: prop(d, "Connected").unwrap_or(false),
                busy: st.busy.contains(&address),
                rssi: prop(d, "RSSI"),
                battery: ifs
                    .get("org.bluez.Battery1")
                    .and_then(|b| prop(b, "Percentage")),
                audio,
                profiles: BtProfile::offered(&uuids),
                name,
                address,
            })
        })
        .collect();
    sort_devices(&mut devices);
    BtStatus {
        adapter: Some(BtAdapter {
            name: prop(a, "Alias")
                .or_else(|| prop(a, "Name"))
                .unwrap_or_default(),
            address: prop(a, "Address").unwrap_or_default(),
            powered: prop(a, "Powered").unwrap_or(false),
            discovering: prop(a, "Discovering").unwrap_or(false),
        }),
        devices,
        prompt: st.prompt.clone(),
        last_error: st.last_error.clone(),
    }
}

// ---------------------------------------------------------------- agent ----

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

struct Agent {
    shared: Shared,
}

impl Agent {
    /// Only pairings started from the TV are answered.
    fn asked(&self, device: &OwnedObjectPath) -> Result<(), AgentError> {
        if self
            .shared
            .lock()
            .unwrap()
            .pairing
            .contains(device.as_str())
        {
            Ok(())
        } else {
            log::info!("bt: refused a pairing nobody asked for ({device})");
            Err(AgentError::Rejected("pair from the TV's settings".into()))
        }
    }

    fn show(&self, device: &OwnedObjectPath, code: String) {
        let Some(bus) = bus() else { return };
        let props: Props = bus
            .call_method(
                Some(BLUEZ),
                device.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &("org.bluez.Device1",),
            )
            .and_then(|r| r.body().deserialize())
            .unwrap_or_default();
        let address: String = prop(&props, "Address").unwrap_or_default();
        let name: String = prop(&props, "Alias").unwrap_or_else(|| address.clone());
        log::info!("bt: {name}: type the code shown on the TV, then Enter");
        self.shared.lock().unwrap().prompt = Some(BtPrompt {
            address,
            name,
            code,
        });
        wake();
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    /// Legacy pairing: keyboards get a random PIN to type; everything else
    /// (old controllers and headsets) the usual "0000".
    fn request_pin_code(&self, device: OwnedObjectPath) -> Result<String, AgentError> {
        self.asked(&device)?;
        let icon: String = bus()
            .and_then(|b| device_prop(&b, &device, "Icon"))
            .unwrap_or_default();
        if icon == "input-keyboard" {
            let pin = format!("{:06}", random() % 1_000_000);
            self.show(&device, pin.clone());
            Ok(pin)
        } else {
            Ok("0000".into())
        }
    }

    fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) -> Result<(), AgentError> {
        self.asked(&device)?;
        self.show(&device, pincode);
        Ok(())
    }

    /// The TV has no keypad to type a passkey the device shows.
    fn request_passkey(&self, device: OwnedObjectPath) -> Result<u32, AgentError> {
        self.asked(&device)?;
        Err(AgentError::Rejected(
            "can't type a passkey on the TV".into(),
        ))
    }

    fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        if self.asked(&device).is_ok() && entered == 0 {
            self.show(&device, format!("{passkey:06}"));
        }
    }

    /// Numeric comparison and "just works": accepted for pairings the user
    /// started (the TV has nothing to compare a number on).
    fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        _passkey: u32,
    ) -> Result<(), AgentError> {
        self.asked(&device)
    }

    fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), AgentError> {
        self.asked(&device)
    }

    /// A profile connection from a device that isn't trusted: a paired
    /// device with Auto connect off (the others are trusted), allowed only
    /// while the user is connecting it; or a pairing in progress.
    fn authorize_service(&self, device: OwnedObjectPath, _uuid: String) -> Result<(), AgentError> {
        let address: String = bus()
            .and_then(|b| device_prop(&b, &device, "Address"))
            .unwrap_or_default();
        if self.shared.lock().unwrap().manual.contains(&address) {
            Ok(())
        } else {
            self.asked(&device)
        }
    }

    fn cancel(&self) {
        log::info!("bt: BlueZ cancelled the pairing question");
        self.shared.lock().unwrap().prompt = None;
        wake();
    }
}

fn random() -> u32 {
    let mut b = [0u8; 4];
    unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    u32::from_ne_bytes(b)
}

// ------------------------------------------------------------- commands ----

/// What a failed BlueZ call means for the user.
fn bluez_error(e: &zbus::Error) -> String {
    let name = match e {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        other => return other.to_string(),
    };
    match name.trim_start_matches("org.bluez.Error.") {
        "AuthenticationFailed" | "AuthenticationRejected" => {
            "Pairing failed. Put the device in pairing mode and try again.".into()
        }
        "AuthenticationCanceled" | "Canceled" => "Pairing was cancelled.".into(),
        "AuthenticationTimeout" | "ConnectionAttemptFailed" | "Failed" | "PageTimeout" => {
            "The device didn't answer. Make sure it's on, nearby and in pairing mode.".into()
        }
        "InProgress" => "Already in progress.".into(),
        "NotReady" => "Bluetooth isn't ready yet.".into(),
        "NotAvailable" | "NotSupported" => "This device isn't supported.".into(),
        other => format!("Bluetooth error ({other})."),
    }
}

fn device_path(objs: &Objects, address: &str) -> Option<(String, String)> {
    objs.iter().find_map(|(p, ifs)| {
        let d = ifs.get("org.bluez.Device1")?;
        (prop::<String>(d, "Address").as_deref() == Some(address)).then(|| {
            (
                p.to_string(),
                prop(d, "Alias").unwrap_or_else(|| address.to_string()),
            )
        })
    })
}

fn call(bus: &Bus, path: &str, iface: &str, method: &str) -> zbus::Result<()> {
    bus.call_method(Some(BLUEZ), path, Some(iface), method, &())
        .map(|_| ())
}

fn set_prop(bus: &Bus, path: &str, iface: &str, name: &str, value: Value<'_>) -> zbus::Result<()> {
    bus.call_method(
        Some(BLUEZ),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &(iface, name, value),
    )
    .map(|_| ())
}

/// Run a slow BlueZ call (pair, connect) in its own thread, the device
/// shown busy meanwhile.
fn spawn_device_call(
    shared: &Shared,
    address: String,
    name: String,
    f: impl FnOnce(&Bus) -> zbus::Result<()> + Send + 'static,
) {
    let shared = shared.clone();
    shared.lock().unwrap().busy.insert(address.clone());
    std::thread::spawn(move || {
        let r = bus()
            .ok_or(zbus::Error::Failure("no bus".into()))
            .and_then(|b| f(&b));
        {
            let mut st = shared.lock().unwrap();
            st.busy.remove(&address);
            if let Err(e) = r {
                st.error(&address, &name, bluez_error(&e));
            }
        }
        wake();
    });
}

fn command(shared: &Shared, req: BtRequest) -> Result<(), String> {
    if !managing() {
        return Err("btd only observes on this machine (no --manage)".into());
    }
    let bus = &bus().ok_or("Bluetooth isn't available (no system bus)")?;
    let objs = BLUEZ_OBJECTS
        .get()
        .and_then(|f| f.objects())
        .ok_or("Bluetooth isn't available (bluetoothd isn't running)")?;
    let (apath, a) = adapter(&objs).ok_or("No Bluetooth adapter")?;
    if !prop::<bool>(a, "Powered").unwrap_or(false) {
        return match req {
            BtRequest::Scan { on: false } | BtRequest::Status | BtRequest::Subscribe => Ok(()),
            _ => Err("Bluetooth is off".into()),
        };
    }
    let find = |address: &str| {
        device_path(&objs, address).ok_or_else(|| format!("{address} isn't in range"))
    };
    match req {
        BtRequest::Scan { on: true } => {
            shared.lock().unwrap().scan_until = Some(Instant::now() + SCAN_LEASE);
            match call(bus, &apath, "org.bluez.Adapter1", "StartDiscovery") {
                Err(e) if bluez_error(&e).contains("in progress") => Ok(()),
                r => r.map_err(|e| bluez_error(&e)),
            }
        }
        BtRequest::Scan { on: false } => {
            shared.lock().unwrap().scan_until = None;
            let _ = call(bus, &apath, "org.bluez.Adapter1", "StopDiscovery");
            Ok(())
        }
        BtRequest::Pair { address } => {
            let (path, name) = find(&address)?;
            log::info!("bt: pairing {name} ({address})");
            {
                let mut st = shared.lock().unwrap();
                st.pairing.insert(path.clone());
                st.manual.insert(address.clone());
            }
            let s = shared.clone();
            spawn_device_call(shared, address.clone(), name.clone(), move |bus| {
                // Discovery slows connections down: stop it for the pairing.
                let _ = call(bus, &apath, "org.bluez.Adapter1", "StopDiscovery");
                let r = match call(bus, &path, "org.bluez.Device1", "Pair") {
                    Err(zbus::Error::MethodError(n, _, _))
                        if n.as_str() == "org.bluez.Error.AlreadyExists" =>
                    {
                        Ok(())
                    }
                    r => r,
                };
                {
                    let mut st = s.lock().unwrap();
                    st.pairing.remove(&path);
                    st.prompt = None;
                }
                wake();
                r?;
                log::info!("bt: paired {name}");
                // Trusted or not (Auto connect) is set by the poll.
                call(bus, &path, "org.bluez.Device1", "Connect")?;
                log::info!("bt: connected {name}");
                Ok(())
            });
            Ok(())
        }
        BtRequest::Connect { address } => {
            let (path, name) = find(&address)?;
            log::info!("bt: connecting {name}");
            {
                let mut st = shared.lock().unwrap();
                st.manual.insert(address.clone());
                st.held_off.remove(&address);
            }
            spawn_device_call(shared, address, name, move |bus| {
                call(bus, &path, "org.bluez.Device1", "Connect")
            });
            Ok(())
        }
        BtRequest::Disconnect { address } => {
            let (path, name) = find(&address)?;
            log::info!("bt: disconnecting {name}");
            {
                let mut st = shared.lock().unwrap();
                st.manual.remove(&address);
                st.held_off.insert(address.clone(), false);
            }
            call(bus, &path, "org.bluez.Device1", "Disconnect").map_err(|e| bluez_error(&e))
        }
        BtRequest::Forget { address } => {
            let (path, name) = find(&address)?;
            log::info!("bt: forgetting {name}");
            {
                let mut st = shared.lock().unwrap();
                st.manual.remove(&address);
                st.held_off.remove(&address);
            }
            let p = ObjectPath::try_from(path.as_str()).map_err(|e| e.to_string())?;
            bus.call_method(
                Some(BLUEZ),
                apath.as_str(),
                Some("org.bluez.Adapter1"),
                "RemoveDevice",
                &(p,),
            )
            .map(|_| ())
            .map_err(|e| bluez_error(&e))
        }
        BtRequest::Status | BtRequest::Subscribe => Ok(()),
    }
}

// -------------------------------------------------------------- testbed ----

/// QEMU testbed only: the far side of a pairing, on a virtual controller
/// (btvirt). It accepts everything, and is BlueZ's default agent so the
/// questions a pairing raises on that controller come to it (btd's own
/// agent answers for the pairings btd starts).
struct TestbedAgent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl TestbedAgent {
    fn release(&self) {}
    fn request_pin_code(&self, _device: OwnedObjectPath) -> String {
        "0000".into()
    }
    fn display_pin_code(&self, _device: OwnedObjectPath, _pincode: String) {}
    fn request_passkey(&self, _device: OwnedObjectPath) -> u32 {
        0
    }
    fn display_passkey(&self, _device: OwnedObjectPath, _passkey: u32, _entered: u16) {}
    fn request_confirmation(&self, _device: OwnedObjectPath, _passkey: u32) {}
    fn request_authorization(&self, _device: OwnedObjectPath) {}
    fn authorize_service(&self, _device: OwnedObjectPath, _uuid: String) {}
    fn cancel(&self) {}
}

/// Make adapter `hci` (a btvirt controller) a speaker anyone can pair
/// with: "TVOS Test Speaker", discoverable and pairable. bluez-alsa
/// (`-i <hci> -p a2dp-sink`) gives it the A2DP sink.
fn testbed_peer(hci: &str) -> ! {
    let path = format!("/org/bluez/{hci}");
    // D-Bus object paths: letters, digits and underscores only.
    let agent = "/tvos/btd/testbed_agent";
    let system = SystemBus::new(move |b| b.object_server().at(agent, TestbedAgent).map(|_| ()));
    let mut ready = false;
    loop {
        let bus = system.wait();
        let present = match objects(&bus) {
            Ok(o) => o.keys().any(|p| p.as_str() == path),
            Err(e) => {
                system.check(&e);
                false
            }
        };
        if present {
            let a = ObjectPath::try_from(agent).unwrap();
            let _ = bus.call_method(
                Some(BLUEZ),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RegisterAgent",
                &(a.clone(), "NoInputNoOutput"),
            );
            let _ = bus.call_method(
                Some(BLUEZ),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RequestDefaultAgent",
                &(a,),
            );
            let i = "org.bluez.Adapter1";
            let r = set_prop(&bus, &path, i, "Alias", Value::from("TVOS Test Speaker"))
                .and_then(|_| set_prop(&bus, &path, i, "Powered", Value::from(true)))
                .and_then(|_| set_prop(&bus, &path, i, "DiscoverableTimeout", Value::from(0u32)))
                .and_then(|_| set_prop(&bus, &path, i, "Discoverable", Value::from(true)))
                .and_then(|_| set_prop(&bus, &path, i, "Pairable", Value::from(true)));
            match r {
                Ok(()) if !ready => {
                    log::info!("testbed: {hci} is \"TVOS Test Speaker\", discoverable");
                    ready = true;
                }
                Err(e) => log::warn!("testbed: {hci}: {e}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

// --------------------------------------------------------- auto connect ----

/// Each paired device's Auto connect setting (`off`: the addresses with it
/// off), applied once a poll:
///   - on: trusted (BlueZ lets it connect by itself, no question asked);
///     headphones and speakers that aren't connected are asked to connect
///     at once (boot, Bluetooth switched on) and then every `AUTO_RETRY`,
///     unless the user disconnected them, a scan or pairing is running, or
///     another one is connected already (paging would stutter its sound);
///   - off: not trusted, so a connection it starts goes to the agent, which
///     refuses it unless the user is connecting it (`State::manual`); one
///     that gets through anyway (LE devices: BlueZ connects them when they
///     advertise) is disconnected.
fn auto_connect(
    bus: &Bus,
    objs: &Objects,
    shared: &Shared,
    st: &BtStatus,
    off: &[String],
    next_try: &mut HashMap<String, Instant>,
) {
    enum Do {
        Trust(bool),
        Drop,
        Try,
    }
    let now = Instant::now();
    let mut todo: Vec<(String, String, Do)> = Vec::new();
    {
        let mut s = shared.lock().unwrap();
        let audio_connected = st
            .devices
            .iter()
            .any(|d| d.paired && d.audio && d.connected);
        let mut quiet =
            s.scan_until.is_none() && s.pairing.is_empty() && !s.auto_trying && !audio_connected;
        for d in st.devices.iter().filter(|d| d.paired) {
            let auto = !off.contains(&d.address);
            let Some((path, name)) = device_path(objs, &d.address) else {
                continue;
            };
            let trusted = OwnedObjectPath::try_from(path.as_str())
                .ok()
                .and_then(|p| {
                    objs.get(&p)?
                        .get("org.bluez.Device1")
                        .and_then(|p| prop::<bool>(p, "Trusted"))
                })
                .unwrap_or(false);
            if trusted != auto {
                todo.push((path.clone(), name.clone(), Do::Trust(auto)));
                // Turned off while connected: that connection stands, the
                // setting is for the next ones.
                if !auto && d.connected {
                    s.manual.insert(d.address.clone());
                }
            }
            if d.connected {
                if s.held_off.get(&d.address) == Some(&true) {
                    s.held_off.remove(&d.address);
                }
                if !auto && !d.busy && !s.manual.contains(&d.address) {
                    todo.push((path, name, Do::Drop));
                }
                continue;
            }
            if !d.busy {
                // A connection the user made is over.
                s.manual.remove(&d.address);
            }
            if let Some(seen) = s.held_off.get_mut(&d.address) {
                *seen = true;
                continue;
            }
            if !quiet || !auto || !d.audio || d.busy {
                continue;
            }
            if next_try.get(&d.address).is_some_and(|t| now < *t) {
                continue;
            }
            // One device at a time: paging is one at a time anyway.
            next_try.insert(d.address.clone(), now + AUTO_RETRY);
            s.auto_trying = true;
            quiet = false;
            todo.push((path, name, Do::Try));
        }
    }
    // Not under the lock: the agent and IPC requests need it.
    for (path, name, what) in todo {
        match what {
            Do::Trust(auto) => match set_prop(
                bus,
                &path,
                "org.bluez.Device1",
                "Trusted",
                Value::from(auto),
            ) {
                Ok(()) => log::info!(
                    "bt: {name}: auto connect {}",
                    if auto { "on" } else { "off" }
                ),
                Err(e) => log::warn!("bt: {name}: can't set Trusted: {e}"),
            },
            Do::Drop => {
                log::info!("bt: {name} connected by itself, auto connect is off: disconnected");
                let _ = call(bus, &path, "org.bluez.Device1", "Disconnect");
            }
            Do::Try => {
                let (b, sh) = (bus.clone(), shared.clone());
                std::thread::spawn(move || {
                    match call(&b, &path, "org.bluez.Device1", "Connect") {
                        Ok(()) => log::info!("bt: reconnected {name}"),
                        Err(e) => log::debug!("bt: {name} didn't come back: {e}"),
                    }
                    sh.lock().unwrap().auto_trying = false;
                    wake();
                });
            }
        }
    }
}

// ------------------------------------------------------------- profiles ----

/// Each connected paired device's profiles as its page says
/// (`bt_profiles_off`): the ones switched off are disconnected whenever it
/// connects (BlueZ connects everything a device offers), and connected
/// again when switched back on. `applied`: what was done for each device
/// this connection, so nothing is asked twice.
fn apply_profiles(
    bus: &Bus,
    objs: &Objects,
    st: &BtStatus,
    off: &std::collections::BTreeMap<String, Vec<String>>,
    applied: &mut HashMap<String, Vec<BtProfile>>,
) {
    for d in st.devices.iter().filter(|d| d.paired) {
        if !d.connected {
            applied.remove(&d.address);
            continue;
        }
        let want_off: Vec<BtProfile> = d
            .profiles
            .iter()
            .copied()
            .filter(|p| {
                off.get(&d.address)
                    .is_some_and(|v| v.iter().any(|x| x == p.as_str()))
            })
            .collect();
        let before = applied.get(&d.address).cloned().unwrap_or_default();
        if applied.contains_key(&d.address) && before == want_off {
            continue;
        }
        let Some((path, name)) = device_path(objs, &d.address) else {
            continue;
        };
        let offered: Vec<String> = OwnedObjectPath::try_from(path.as_str())
            .ok()
            .and_then(|p| {
                objs.get(&p)?
                    .get("org.bluez.Device1")
                    .map(|d| prop_strings(d, "UUIDs"))
            })
            .unwrap_or_default();
        let uuids = |p: BtProfile| {
            p.uuids()
                .iter()
                .filter(|u| offered.iter().any(|x| x.eq_ignore_ascii_case(u)))
                .map(|u| u.to_string())
                .collect::<Vec<_>>()
        };
        for p in want_off.iter().filter(|p| !before.contains(p)) {
            for u in uuids(*p) {
                match bus.call_method(
                    Some(BLUEZ),
                    path.as_str(),
                    Some("org.bluez.Device1"),
                    "DisconnectProfile",
                    &(u.as_str(),),
                ) {
                    Ok(_) => log::info!("bt: {name}: {} off", p.as_str()),
                    Err(e) => {
                        log::info!("bt: {name}: {} off (it wasn't connected: {e})", p.as_str())
                    }
                }
            }
        }
        for p in before.iter().filter(|p| !want_off.contains(p)) {
            for u in uuids(*p) {
                match bus.call_method(
                    Some(BLUEZ),
                    path.as_str(),
                    Some("org.bluez.Device1"),
                    "ConnectProfile",
                    &(u.as_str(),),
                ) {
                    Ok(_) => log::info!("bt: {name}: {} on", p.as_str()),
                    Err(e) => log::warn!("bt: {name}: can't connect {} ({u}): {e}", p.as_str()),
                }
            }
        }
        applied.insert(d.address.clone(), want_off);
    }
}

// ----------------------------------------------------------------- main ----

/// Bluetooth forever: wait for bluetoothd, register the agent, power the
/// adapter on or off as the setting says, then keep the status fresh.
fn run(shared: Shared) {
    let agent_shared = shared.clone();
    let system = BUS.get_or_init(|| {
        SystemBus::new(move |b| {
            if managing() {
                b.object_server().at(
                    AGENT_PATH,
                    Agent {
                        shared: agent_shared.clone(),
                    },
                )?;
            }
            Ok(())
        })
    });
    // bluetoothd's unique bus name and ours when the agent was registered:
    // a new one (bluetoothd restarted, however fast, or we reconnected to
    // the bus) means registering again.
    let mut agent_owner: Option<(String, String)> = None;
    let mut adapter_seen: Option<String> = None;
    // When each paired device is next tried (Auto connect); empty at boot
    // and when Bluetooth is switched on, so they are tried at once.
    let mut next_try: HashMap<String, Instant> = HashMap::new();
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut profiles_applied: HashMap<String, Vec<BtProfile>> = HashMap::new();
    let mut settings = tvos_settings::Reader::watched(wake);
    let follower = BLUEZ_OBJECTS.get_or_init(|| Follower::start(system, BLUEZ, "/", wake));
    loop {
        let bus = system.wait();
        match follower.objects() {
            Some(objs) => {
                // Observing only: nothing to register.
                let owner = if managing() {
                    bus_owner(&bus, BLUEZ)
                } else {
                    None
                };
                if let Some(owner) = owner.filter(|o| agent_owner.as_ref() != Some(o)) {
                    let path = ObjectPath::try_from(AGENT_PATH).unwrap();
                    let r = bus
                        .call_method(
                            Some(BLUEZ),
                            "/org/bluez",
                            Some("org.bluez.AgentManager1"),
                            "RegisterAgent",
                            &(path.clone(), "KeyboardDisplay"),
                        )
                        .and_then(|_| {
                            bus.call_method(
                                Some(BLUEZ),
                                "/org/bluez",
                                Some("org.bluez.AgentManager1"),
                                "RequestDefaultAgent",
                                &(path,),
                            )
                        });
                    match r {
                        Ok(_) => {
                            if agent_owner.as_ref().is_some_and(|(b, _)| *b != owner.0) {
                                // A new bluetoothd: paired headphones are
                                // asked back at once, as at boot.
                                log::info!("bt: bluetoothd restarted; agent registered again");
                                next_try.clear();
                            } else {
                                log::info!("bt: connected to bluetoothd");
                            }
                            agent_owner = Some(owner);
                        }
                        Err(e) => log::warn!("bt: cannot register the agent: {e}"),
                    }
                }
                let apath = adapter(&objs).map(|(p, a)| {
                    (
                        p,
                        prop::<bool>(a, "Powered").unwrap_or(false),
                        prop::<String>(a, "Address"),
                    )
                });
                match &apath {
                    Some((p, powered, address)) => {
                        if adapter_seen.as_deref() != Some(p.as_str()) {
                            log::info!("bt: adapter {p} ({})", address.clone().unwrap_or_default());
                            adapter_seen = Some(p.clone());
                        }
                        // The adapter as the setting says. Off, BlueZ
                        // disconnects every device and stops any scan.
                        let want = settings.get().bluetooth_enabled;
                        if *powered != want && managing() {
                            let onoff = if want { "on" } else { "off" };
                            match set_prop(
                                &bus,
                                p,
                                "org.bluez.Adapter1",
                                "Powered",
                                Value::from(want),
                            ) {
                                Ok(()) => log::info!("bt: adapter {onoff}"),
                                Err(e) => log::warn!("bt: can't turn the adapter {onoff}: {e}"),
                            }
                            if want {
                                // Back on: ask paired headphones to come
                                // back at once, as at boot.
                                next_try.clear();
                            } else {
                                let mut s = shared.lock().unwrap();
                                s.scan_until = None;
                                s.prompt = None;
                            }
                        }
                    }
                    None if adapter_seen.take().is_some() => log::info!("bt: adapter gone"),
                    None => {}
                }
                let (st, lease_over) = {
                    let mut s = shared.lock().unwrap();
                    let over = s.scan_until.is_some_and(|t| Instant::now() >= t);
                    if over {
                        s.scan_until = None;
                    }
                    (status(&objs, &s), over)
                };
                // Not under the lock: the agent and IPC requests need it.
                if lease_over {
                    if let Some((p, ..)) = &apath {
                        let _ = call(&bus, p, "org.bluez.Adapter1", "StopDiscovery");
                    }
                    log::info!("bt: scan stopped (not renewed)");
                }
                // Log what the scan finds (the smoke test waits for it).
                for d in st.devices.iter().filter(|d| !d.paired) {
                    if !known.contains_key(&d.address) {
                        known.insert(d.address.clone(), false);
                        log::info!("bt: found {} ({:?}, {})", d.name, d.kind, d.address);
                    }
                }
                // Log connections.
                for d in st.devices.iter().filter(|d| d.paired) {
                    if known.insert(d.address.clone(), d.connected) != Some(d.connected) {
                        log::info!(
                            "bt: {} ({:?}, {}) {}",
                            d.name,
                            d.kind,
                            d.address,
                            if d.connected {
                                "connected"
                            } else {
                                "not connected"
                            }
                        );
                    }
                }
                if managing() && st.adapter.as_ref().is_some_and(|a| a.powered) {
                    let off = settings.get().bt_auto_connect_off.clone();
                    auto_connect(&bus, &objs, &shared, &st, &off, &mut next_try);
                    let profiles_off = settings.get().bt_profiles_off.clone();
                    apply_profiles(&bus, &objs, &st, &profiles_off, &mut profiles_applied);
                }
                shared.lock().unwrap().set_status(st);
            }
            None => {
                // bluetoothd isn't running (yet, or restarting), or the bus
                // went away. A new connection or a new bluetoothd must
                // register the agent again.
                if agent_owner.take().is_some() {
                    log::warn!("bt: lost bluetoothd");
                }
                let mut s = shared.lock().unwrap();
                let last_error = s.last_error.clone();
                s.set_status(BtStatus {
                    last_error,
                    ..Default::default()
                });
            }
        }
        // Asleep until something changes, or the next deadline: the scan
        // lease running out, or a device's next Auto connect try.
        let now = Instant::now();
        let deadline = shared
            .lock()
            .unwrap()
            .scan_until
            .into_iter()
            .chain(next_try.values().copied().filter(|t| *t > now))
            .min();
        WAKE.wait(deadline);
    }
}

/// Become bluez-alsa, with the codecs, LDAC rate and profiles of
/// `bluetooth.toml` (init runs bluealsa through this, so it supervises
/// bluealsa itself). Arguments after `--exec-bluealsa` go to bluealsa as
/// they are; with a `-p` among them, the policy's profiles are left out.
fn exec_bluealsa(extra: &[String]) -> ! {
    use std::os::unix::process::CommandExt;
    let policy = match tvos_policy::BluetoothPolicy::load() {
        Ok(p) => p,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let own_profiles = extra
        .iter()
        .any(|a| a == "-p" || a.starts_with("--profile"));
    let built = match std::process::Command::new("/usr/bin/bluealsa")
        .arg("--help")
        .output()
    {
        Ok(o) => built_codecs(&String::from_utf8_lossy(&o.stdout)),
        Err(e) => {
            log::error!("can't ask bluealsa its codecs: {e}");
            vec![]
        }
    };
    let missing: Vec<&String> = policy
        .codecs
        .iter()
        .filter(|c| !built.iter().any(|b| b.eq_ignore_ascii_case(c)))
        .collect();
    if !missing.is_empty() {
        log::warn!("bluetooth.toml lists codecs this bluealsa wasn't built with: {missing:?}; left out (built: {built:?})");
    }
    let mut args = policy.bluealsa_args(!own_profiles, &built);
    args.extend(extra.iter().cloned());
    log::info!("bluealsa {}", args.join(" "));
    let e = std::process::Command::new("/usr/bin/bluealsa")
        .args(&args)
        .exec();
    log::error!("can't run bluealsa: {e}");
    std::process::exit(1);
}

/// The A2DP codecs a bluealsa was built with, from `bluealsa --help`
/// ("Available BT audio codecs:", then "a2dp-source:" and "a2dp-sink:"
/// lines listing them).
fn built_codecs(help: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for line in help
        .lines()
        .skip_while(|l| !l.starts_with("Available BT audio codecs"))
    {
        let line = line.trim();
        if let Some(list) = line
            .strip_prefix("a2dp-source:")
            .or_else(|| line.strip_prefix("a2dp-sink:"))
        {
            for c in list.split(',').map(str::trim).filter(|c| !c.is_empty()) {
                if !v.iter().any(|x| x.eq_ignore_ascii_case(c)) {
                    v.push(c.to_string());
                }
            }
        }
    }
    v
}

fn main() {
    tvos_ipc::logger::init("btd");
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--exec-bluealsa") {
        exec_bluealsa(&args[i + 1..]);
    }
    // QEMU testbed only (services.d/bt-testbed.toml).
    if let Some(hci) = args
        .iter()
        .position(|a| a == "--testbed-peer")
        .and_then(|i| args.get(i + 1))
    {
        testbed_peer(hci);
    }
    let manage = std::env::args().any(|a| a == "--manage");
    MANAGE.store(manage, std::sync::atomic::Ordering::Relaxed);
    if !manage {
        log::info!("observe-only mode (pass --manage to pair and connect)");
    }
    let shared: Shared = Arc::default();
    {
        let shared = shared.clone();
        std::thread::spawn(move || run(shared));
    }
    let server = match Server::bind("btd") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    server.serve(move |mut c| {
        while let Ok(Some(req)) = c.recv::<BtRequest>() {
            let reply = match req {
                BtRequest::Status => BtResponse::Status(shared.lock().unwrap().status.clone()),
                BtRequest::Subscribe => {
                    let st = shared.lock().unwrap();
                    st.publisher
                        .subscribe(&c, &BtResponse::Status(st.status.clone()));
                    continue;
                }
                other => {
                    let r = command(&shared, other);
                    // Busy, scan lease, held off: the loop shows them.
                    wake();
                    match r {
                        Ok(()) => BtResponse::Ok,
                        Err(message) => BtResponse::Error { message },
                    }
                }
            };
            if c.send(&reply).is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, paired: bool, rssi: Option<i16>) -> BtDevice {
        BtDevice {
            address: name.into(),
            name: name.into(),
            kind: BtDeviceKind::Other,
            paired,
            connected: false,
            busy: false,
            rssi,
            battery: None,
            audio: false,
            profiles: vec![],
        }
    }

    #[test]
    fn codecs_bluealsa_was_built_with() {
        let help = "Usage:\n  bluealsa [OPTION]...\n\nAvailable BT audio codecs:\n  a2dp-source:\tSBC, MPEG24, aptX, aptX-HD\n  a2dp-sink:\tSBC, MPEG24, FastStream\n  hfp-*:\tCVSD, LC3-SWB\n";
        assert_eq!(
            built_codecs(help),
            vec!["SBC", "MPEG24", "aptX", "aptX-HD", "FastStream"]
        );
        assert!(built_codecs("no list here").is_empty());
    }

    #[test]
    fn device_kinds() {
        assert_eq!(
            kind("input-gaming", None, "Xbox Wireless Controller"),
            BtDeviceKind::Controller
        );
        assert_eq!(
            kind("", Some(0x03C4), "Xbox Wireless Controller"),
            BtDeviceKind::Controller
        );
        assert_eq!(
            kind("audio-headset", None, "WH-1000XM4"),
            BtDeviceKind::Headphones
        );
        assert_eq!(kind("audio-card", None, "Soundbar"), BtDeviceKind::Speaker);
        assert_eq!(kind("input-keyboard", None, "K380"), BtDeviceKind::Keyboard);
        assert_eq!(kind("", Some(0x0180), "Remote"), BtDeviceKind::Remote);
        // No class or appearance: the name tells.
        assert_eq!(
            kind("", None, "DualSense Wireless Controller"),
            BtDeviceKind::Controller
        );
        assert_eq!(kind("", None, "Thing"), BtDeviceKind::Other);
    }

    #[test]
    fn paired_first_then_strongest() {
        let mut v = vec![
            dev("weak", false, Some(-80)),
            dev("Zed", true, None),
            dev("strong", false, Some(-40)),
            dev("abc", true, None),
        ];
        sort_devices(&mut v);
        let names: Vec<&str> = v.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["abc", "Zed", "strong", "weak"]);
    }
}
