//! matte-devd: device hotplug.
//!
//! Listens to kernel uevents on netlink. Every USB device is accepted: the
//! kernel binds whichever built-in driver fits (keyboards, game
//! controllers, drives, network adapters, the CEC adapter), and devd tells
//! subscribers what was plugged in (decision 0005).
//!
//! It owns storage (see `storage.rs`): with `--manage`, drives that aren't
//! part of the system are mounted as `policy/storage.toml` says and
//! published to subscribers as a volume list. Without it (development) it
//! only reports.
//!
//! It also publishes the batteries of connected devices (see `battery.rs`),
//! and the Xbox Wireless Adapter: its firmware, downloaded when the viewer
//! asks, and pairing (see `xbox.rs`).

mod battery;
mod storage;
mod xbox;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use matte_ipc::*;
use matte_policy::{StoragePolicy, XboxAdapterPolicy};

/// What subscribers are told when they come.
#[derive(Default)]
struct State {
    volumes: Vec<Volume>,
    /// `None` until they were read.
    batteries: Option<Vec<Battery>>,
    /// The Xbox Wireless Adapter plugged in, as last told.
    xbox: Option<XboxAdapter>,
    /// What devd is doing about the adapter's firmware: downloading it,
    /// or the last download's failure.
    xbox_download: Option<AdapterFirmware>,
}

type Shared = Arc<Mutex<State>>;

/// Where USB devices are in sysfs.
const SYS_USB: &str = "/sys/bus/usb/devices";

/// xbox-adapter.toml, `None` if it can't be read: devd goes on without the
/// adapter rather than without drives.
fn xbox_policy() -> Option<&'static XboxAdapterPolicy> {
    static POLICY: std::sync::OnceLock<Option<XboxAdapterPolicy>> = std::sync::OnceLock::new();
    POLICY
        .get_or_init(|| {
            XboxAdapterPolicy::load()
                .map_err(|e| log::error!("{e}"))
                .ok()
        })
        .as_ref()
}

/// Look at the Xbox Wireless Adapter again, and tell subscribers if it
/// changed. Returns it.
fn xbox_refresh(state: &Shared, subs: &Publisher) -> Option<XboxAdapter> {
    let policy = xbox_policy()?;
    let mut s = state.lock().unwrap();
    let adapter = xbox::find(Path::new(SYS_USB), policy).map(|f| {
        xbox::status(
            &f,
            &xbox::firmware_dir(),
            s.xbox_download.as_ref(),
            &policy.terms,
        )
    });
    if adapter != s.xbox {
        s.xbox = adapter.clone();
        subs.publish(&DevEvent::XboxAdapter {
            adapter: adapter.clone(),
        });
    }
    adapter
}

/// Download the adapter's firmware in a thread of its own; its progress
/// and outcome are published as the adapter's state. Then plug the adapter
/// in again so the driver loads it.
fn xbox_download(state: &Shared, subs: &Publisher) {
    let Some(found) = xbox_policy().and_then(|p| xbox::find(Path::new(SYS_USB), p)) else {
        return;
    };
    {
        let mut s = state.lock().unwrap();
        if matches!(s.xbox_download, Some(AdapterFirmware::Downloading { .. })) {
            return;
        }
        s.xbox_download = Some(AdapterFirmware::Downloading { bytes: 0 });
    }
    xbox_refresh(state, subs);
    let (state, subs) = (state.clone(), subs.clone());
    std::thread::spawn(move || {
        let mut shown = 0;
        let r = xbox::download(&found.model, &xbox::firmware_dir(), |n| {
            // A state each 64 KB, not one a read.
            if n >> 16 != shown {
                shown = n >> 16;
                state.lock().unwrap().xbox_download =
                    Some(AdapterFirmware::Downloading { bytes: n });
                xbox_refresh(&state, &subs);
            }
        });
        state.lock().unwrap().xbox_download =
            r.err().map(|message| AdapterFirmware::Failed { message });
        xbox_refresh(&state, &subs);
        if state.lock().unwrap().xbox_download.is_none() {
            if let Err(e) = xbox::replug(&found) {
                log::warn!("xbox adapter: can't plug it in again: {e}");
            }
        }
    });
}

/// Let controllers pair with the adapter, or stop; the driver stops by
/// itself after a minute, so look again then.
fn xbox_pair(state: &Shared, subs: &Publisher, on: bool) {
    let Some(found) = xbox_policy().and_then(|p| xbox::find(Path::new(SYS_USB), p)) else {
        return;
    };
    if let Err(e) = xbox::pair(&found, on) {
        log::warn!("xbox adapter: {e}");
    }
    if on {
        let (state, subs) = (state.clone(), subs.clone());
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(61));
            xbox_refresh(&state, &subs);
        });
    }
}

/// Replace the published volume list and tell every subscriber.
fn publish(state: &Shared, subs: &Publisher, volumes: Vec<Volume>) {
    let mut s = state.lock().unwrap();
    s.volumes = volumes.clone();
    subs.publish(&DevEvent::Volumes { volumes });
}

/// Eject the disc in volume `id`; the new volume list and the outcome go to
/// every subscriber (the shell says when it failed). Returns the outcome.
fn eject(
    storage: &Mutex<storage::Storage>,
    state: &Shared,
    subs: &Publisher,
    id: &str,
) -> DevEvent {
    // Music may be playing from it behind another screen: the shell stops
    // it (`Storage::eject` gives it a moment).
    subs.publish(&DevEvent::Ejecting { id: id.to_string() });
    let mut storage = storage.lock().unwrap();
    let error = storage.eject(id).err();
    if let Some(e) = &error {
        log::warn!("storage: {id}: not ejected: {e}");
    }
    publish(state, subs, storage.volumes());
    let ev = DevEvent::Ejected {
        id: id.to_string(),
        error,
    };
    subs.publish(&ev);
    ev
}

/// Interface classes from a device's `descriptors` sysfs file (the device
/// descriptor followed by its configuration descriptors). The kernel reads
/// these before the device is authorized, so they can be checked first.
pub fn interface_classes(desc: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i + 2 <= desc.len() {
        let len = desc[i] as usize;
        if len < 2 {
            break;
        }
        // INTERFACE descriptor: bInterfaceClass at offset 5.
        if desc[i + 1] == 4 && len >= 9 && i + 5 < desc.len() {
            let c = format!("{:02x}", desc[i + 5]);
            if !out.contains(&c) {
                out.push(c);
            }
        }
        i += len;
    }
    out
}

/// Parse a uevent datagram: "action@devpath\0KEY=VALUE\0...".
pub fn parse_uevent(buf: &[u8]) -> Option<HashMap<String, String>> {
    let mut parts = buf.split(|&b| b == 0).filter(|p| !p.is_empty());
    let head = std::str::from_utf8(parts.next()?).ok()?;
    if !head.contains('@') {
        return None; // libudev-formatted messages; we only read the kernel's
    }
    let mut map = HashMap::new();
    for p in parts {
        if let Some((k, v)) = std::str::from_utf8(p).ok()?.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    Some(map)
}

/// "PRODUCT=46d/c52b/1201" -> ("046d", "c52b")
fn ids_from_product(p: &str) -> Option<(String, String)> {
    let mut it = p.split('/');
    let v = u16::from_str_radix(it.next()?, 16).ok()?;
    let d = u16::from_str_radix(it.next()?, 16).ok()?;
    Some((format!("{v:04x}"), format!("{d:04x}")))
}

fn read(path: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(path.join(file))
        .ok()
        .map(|s| s.trim().to_string())
}

/// A USB device was plugged in (or was there at boot): log what it is and
/// tell subscribers.
fn connected(sys: &Path, vendor: &str, product: &str, class: &str, subs: Option<&Publisher>) {
    let id = format!("{vendor}:{product}");
    let name = read(sys, "product").unwrap_or_else(|| format!("USB device {id}"));
    let interfaces = std::fs::read(sys.join("descriptors"))
        .map(|d| interface_classes(&d))
        .unwrap_or_default();
    log::info!("connected {id} ({name}, class {class}, interfaces {interfaces:?})");
    // Hubs say nothing; drives are announced as volumes once mounted.
    let drive = !interfaces.is_empty() && interfaces.iter().all(|i| i == "08");
    if class != "09" && !drive {
        if let Some(s) = subs {
            s.publish(&DevEvent::Connected { id, name });
        }
    }
}

/// Devices present at boot: logged, not announced.
fn coldplug() {
    let Ok(entries) = std::fs::read_dir("/sys/bus/usb/devices") else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let sys = e.path();
        // Root hubs ("usb1") and interfaces ("1-1:1.0") aren't devices.
        if name.starts_with("usb") || name.contains(':') {
            continue;
        }
        let (Some(v), Some(p)) = (read(&sys, "idVendor"), read(&sys, "idProduct")) else {
            continue;
        };
        let class = read(&sys, "bDeviceClass").unwrap_or_default();
        connected(&sys, &v, &p, &class, None);
    }
}

fn netlink_socket() -> std::io::Result<i32> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as u16;
    addr.nl_groups = 1; // kernel uevents
    let r = unsafe {
        libc::bind(
            fd,
            &addr as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_nl>() as u32,
        )
    };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // A stick with several partitions, or a hub full of devices, is a
    // burst of uevents: room for it (FORCE, as root, past rmem_max).
    let size: libc::c_int = 4 << 20;
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUFFORCE,
            &size as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as u32,
        )
    };
    Ok(fd)
}

fn main() {
    matte_ipc::logger::init("devd");
    let manage = std::env::args().any(|a| a == "--manage");
    let storage_policy = match StoragePolicy::load() {
        Ok(p) => p,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let subs = Publisher::new();
    let state = Shared::default();
    let storage = Arc::new(Mutex::new(storage::Storage::new(storage_policy, manage)));

    {
        let subs = subs.clone();
        let state = state.clone();
        let storage = storage.clone();
        std::thread::spawn(move || {
            let server = match Server::bind("devd") {
                Ok(s) => s,
                Err(e) => return log::error!("cannot bind socket: {e}"),
            };
            server.serve(move |mut c| match c.recv::<DevRequest>() {
                Ok(Some(DevRequest::Subscribe)) => {
                    // Under the state's lock, as in publish: nothing
                    // published in between is missed.
                    let s = state.lock().unwrap();
                    let mut first = vec![DevEvent::Volumes {
                        volumes: s.volumes.clone(),
                    }];
                    first.extend(
                        s.batteries
                            .clone()
                            .map(|batteries| DevEvent::Batteries { batteries }),
                    );
                    if s.xbox.is_some() {
                        first.push(DevEvent::XboxAdapter {
                            adapter: s.xbox.clone(),
                        });
                    }
                    subs.subscribe_all(&c, &first);
                }
                Ok(Some(DevRequest::Eject { id })) => {
                    let ev = eject(&storage, &state, &subs, &id);
                    let _ = c.send(&ev);
                }
                Ok(Some(DevRequest::XboxAdapterDownload)) => {
                    xbox_download(&state, &subs);
                    let adapter = state.lock().unwrap().xbox.clone();
                    let _ = c.send(&DevEvent::XboxAdapter { adapter });
                }
                Ok(Some(DevRequest::XboxAdapterPair { on })) => {
                    xbox_pair(&state, &subs, on);
                    let adapter = xbox_refresh(&state, &subs);
                    let _ = c.send(&DevEvent::XboxAdapter { adapter });
                }
                _ => {}
            });
        });
    }

    let fd = match netlink_socket() {
        Ok(fd) => fd,
        Err(e) => {
            log::error!("netlink: {e}");
            std::process::exit(1);
        }
    };
    let batteries = Wake::new();
    {
        let (wake, state, subs) = (batteries.clone(), state.clone(), subs.clone());
        std::thread::spawn(move || {
            battery::follow(wake, |list| {
                let mut s = state.lock().unwrap();
                s.batteries = Some(list.clone());
                subs.publish(&DevEvent::Batteries { batteries: list });
            })
        });
    }
    // Open the socket before coldplug so nothing plugged in meanwhile is missed.
    coldplug();
    xbox_refresh(&state, &subs);
    if !manage {
        log::info!("observe-only mode (pass --manage to mount drives)");
    }
    {
        let mut storage = storage.lock().unwrap();
        storage.scan();
        publish(&state, &subs, storage.volumes());
    }

    let mut buf = vec![0u8; 8192];
    // Volume changes are published once per burst of uevents (a stick with
    // two partitions is one change for the user, not two).
    let mut dirty = false;
    loop {
        if dirty {
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut pfd, 1, 300) } == 0 {
                publish(&state, &subs, storage.lock().unwrap().volumes());
                dirty = false;
                continue;
            }
        }
        let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut _, buf.len(), 0) };
        if n <= 0 {
            if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) {
                // Uevents were lost: a drive or a battery may have come
                // or gone unseen.
                log::warn!("netlink: uevents lost; looking at the drives again");
                dirty |= storage.lock().unwrap().rescan();
                batteries.wake();
            }
            continue;
        }
        let Some(ev) = parse_uevent(&buf[..n as usize]) else {
            continue;
        };
        let get = |k: &str| ev.get(k).map(String::as_str).unwrap_or("");
        if get("SUBSYSTEM") == "block" {
            let name = get("DEVNAME").trim_start_matches("/dev/");
            if get("DISK_EJECT_REQUEST") == "1" {
                // The drive's button, while its disc is mounted.
                eject(&storage, &state, &subs, name);
                continue;
            }
            let mut storage = storage.lock().unwrap();
            let changed = match get("ACTION") {
                "add" => storage.add(name),
                "remove" => storage.remove(name),
                "change" if get("DEVTYPE") == "disk" => storage.change(name),
                _ => false,
            };
            dirty |= changed;
            continue;
        }
        if get("SUBSYSTEM") == "power_supply" {
            batteries.wake();
            continue;
        }
        // The Xbox Wireless Adapter: it comes or goes, its driver binds,
        // or a controller connects through it (the GIP bus).
        if get("SUBSYSTEM") == "xone-gip"
            || (get("SUBSYSTEM") == "usb"
                && ids_from_product(get("PRODUCT"))
                    .is_some_and(|(v, _)| v == matte_policy::XBOX_ADAPTER_VENDOR))
        {
            xbox_refresh(&state, &subs);
        }
        if get("SUBSYSTEM") != "usb" || get("DEVTYPE") != "usb_device" {
            continue;
        }
        let sys = Path::new("/sys").join(get("DEVPATH").trim_start_matches('/'));
        match get("ACTION") {
            "add" => {
                let Some((v, p)) = ids_from_product(get("PRODUCT")) else {
                    continue;
                };
                let class = get("TYPE")
                    .split('/')
                    .next()
                    .map(|c| format!("{:02x}", c.parse::<u8>().unwrap_or(0)))
                    .unwrap_or_default();
                connected(&sys, &v, &p, &class, Some(&subs));
            }
            "remove" => {
                if let Some((v, p)) = ids_from_product(get("PRODUCT")) {
                    subs.publish(&DevEvent::Removed {
                        id: format!("{v}:{p}"),
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kernel_uevent() {
        let raw = b"add@/devices/pci0000:00/usb1/1-1\0ACTION=add\0DEVPATH=/devices/pci0000:00/usb1/1-1\0SUBSYSTEM=usb\0DEVTYPE=usb_device\0PRODUCT=46d/c52b/1201\0TYPE=0/0/0\0";
        let m = parse_uevent(raw).unwrap();
        assert_eq!(m["SUBSYSTEM"], "usb");
        assert_eq!(
            ids_from_product(&m["PRODUCT"]),
            Some(("046d".into(), "c52b".into()))
        );
    }

    #[test]
    fn reads_interface_classes_from_descriptors() {
        // Device descriptor (18 bytes, class 00), config (9), mass-storage
        // interface (9), two endpoints (7 each).
        let mut d = vec![
            18, 1, 0, 2, 0, 0, 0, 64, 0x81, 0x07, 0x81, 0x55, 0, 1, 1, 2, 3, 1,
        ];
        d.extend([9, 2, 32, 0, 1, 1, 0, 0x80, 50]);
        d.extend([9, 4, 0, 0, 2, 0x08, 0x06, 0x50, 0]);
        d.extend([7, 5, 0x81, 2, 0, 2, 0]);
        d.extend([7, 5, 0x02, 2, 0, 2, 0]);
        assert_eq!(interface_classes(&d), vec!["08".to_string()]);
        // Add a HID interface: both classes are reported.
        d.extend([9, 4, 1, 0, 1, 0x03, 0x01, 0x01, 0]);
        assert_eq!(
            interface_classes(&d),
            vec!["08".to_string(), "03".to_string()]
        );
    }

    #[test]
    fn ignores_udev_messages() {
        assert!(parse_uevent(b"libudev\0\xfe\xed\xca\xfe").is_none());
    }
}
