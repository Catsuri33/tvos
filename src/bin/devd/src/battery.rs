//! The batteries of connected devices (decision 0036): controllers,
//! keyboards, mice and headsets whose driver gives the kernel a
//! `power_supply`. The box's own battery (a laptop's) isn't one of them.
//!
//! On a thread of its own: reading a level can ask the device for it and
//! wait for the answer, which must not hold up the drives.

use std::path::Path;
use std::time::{Duration, Instant};
use matte_ipc::{Battery, BatteryLevel, BtDeviceKind, Wake};

const CLASS: &str = "/sys/class/power_supply";

/// Most drivers say nothing when the level changes (PlayStation, Nintendo)
/// or only when the device feels like it (generic HID): looked at this
/// often, while there is one.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// A device that just came hasn't sent its level yet: looked at again soon,
/// a few times.
const SETTLE: Duration = Duration::from_secs(2);
const SETTLE_LOOKS: u32 = 5;

/// Drivers that send a uevent for every change.
const TELLING: &[&str] = &["logitech-hidpp-device", "steelseries", "hid-corsair-void"];

/// A battery, and whether its driver tells when it changes.
struct Found {
    battery: Battery,
    tells: bool,
}

/// Read the batteries again each time `wake` says so, and when a level may
/// have changed without a word; `changed` gets the list, first as it is at
/// start, then when it differs.
pub fn follow(wake: Wake, changed: impl Fn(Vec<Battery>)) {
    let mut last: Option<Vec<Battery>> = None;
    let mut settling = 0;
    loop {
        let found = read_all(Path::new(CLASS));
        let silent = found.iter().any(|f| !f.tells);
        let list: Vec<Battery> = found.into_iter().map(|f| f.battery).collect();
        let is_new = |b: &Battery| {
            last.as_ref()
                .is_none_or(|l| !l.iter().any(|o| o.id == b.id))
        };
        if list.iter().any(is_new) {
            settling = SETTLE_LOOKS;
        }
        if last.as_ref() != Some(&list) {
            for b in &list {
                log::info!(
                    "battery: {} ({:?}): {:?}{}",
                    b.name,
                    b.kind,
                    b.level,
                    if b.charging { ", charging" } else { "" }
                );
            }
            changed(list.clone());
        }
        let unknown = list.iter().any(|b| b.level.is_none());
        last = Some(list);
        let next = if unknown && settling > 0 {
            settling -= 1;
            Some(SETTLE)
        } else {
            silent.then_some(LOOK_AGAIN)
        };
        wake.wait(next.map(|d| Instant::now() + d));
    }
}

fn read(dir: &Path, file: &str) -> Option<String> {
    let s = std::fs::read_to_string(dir.join(file)).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Every device's battery, by id. A device with two (one per report) is
/// listed once, with the emptier.
fn read_all(class: &Path) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(class) else {
        return vec![];
    };
    let mut out: Vec<Found> = Vec::new();
    for f in entries.flatten().filter_map(|e| read_one(&e.path())) {
        match out.iter_mut().find(|o| o.battery.id == f.battery.id) {
            Some(o) => {
                let rank = |b: &Battery| b.level.map_or(101, BatteryLevel::percent);
                if rank(&f.battery) < rank(&o.battery) {
                    *o = f;
                }
            }
            None => out.push(f),
        }
    }
    out.sort_by(|a, b| a.battery.id.cmp(&b.battery.id));
    out
}

fn read_one(dir: &Path) -> Option<Found> {
    // "Device": it powers a device, not the box.
    if read(dir, "type")? != "Battery" || read(dir, "scope")? != "Device" {
        return None;
    }
    let supply = dir.file_name()?.to_string_lossy().into_owned();
    let device = dir.join("device");
    let uevent = read(&device, "uevent").unwrap_or_default();
    let var = |key: &str| {
        uevent
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let driver = std::fs::read_link(device.join("driver"))
        .ok()
        .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let uniq = var("HID_UNIQ");
    let address = uniq.filter(|u| is_address(u)).map(str::to_uppercase);
    let name = read(dir, "model_name")
        .or_else(|| var("HID_NAME").map(str::to_string))
        .unwrap_or_else(|| "Wireless device".into());
    // What the PlayStation controllers call themselves over USB.
    let name = name
        .strip_prefix("Sony Interactive Entertainment ")
        .unwrap_or(&name)
        .to_string();
    let status = read(dir, "status").unwrap_or_default();
    let there = |file| read(dir, file).is_none_or(|v| v != "0");
    let level = (there("online") && there("present"))
        .then(|| {
            level(
                &status,
                read(dir, "capacity").as_deref(),
                read(dir, "capacity_level").as_deref(),
            )
        })
        .flatten();
    Some(Found {
        battery: Battery {
            id: match (&address, uniq) {
                (Some(a), _) => a.clone(),
                (None, Some(u)) => format!("{}:{u}", var("HID_ID").unwrap_or_default()),
                (None, None) => supply,
            },
            kind: kind(&name, &driver, &key_bits(&device)),
            name,
            address,
            level,
            charging: status == "Charging",
        },
        tells: TELLING.contains(&driver.as_str()),
    })
}

/// The level, if it is one. Drivers give made-up figures before the first
/// report and on errors (PlayStation: 100% then 0%), with a status that
/// says so.
fn level(status: &str, percent: Option<&str>, coarse: Option<&str>) -> Option<BatteryLevel> {
    let percent = percent.and_then(|p| p.parse::<u8>().ok());
    match status {
        "Charging" | "Discharging" | "Full" => {}
        "Not charging" if percent != Some(0) => {}
        _ => return None,
    }
    if let Some(p) = percent {
        return Some(BatteryLevel::Percent(p.min(100)));
    }
    match coarse? {
        "Critical" => Some(BatteryLevel::Critical),
        "Low" => Some(BatteryLevel::Low),
        "Normal" => Some(BatteryLevel::Normal),
        "High" => Some(BatteryLevel::High),
        "Full" => Some(BatteryLevel::Full),
        _ => None,
    }
}

/// "a0:5a:5e:00:00:03"
fn is_address(s: &str) -> bool {
    s.len() == 17
        && s.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// The key capabilities of the device's input nodes, as sysfs writes them:
/// 64-bit words in hexadecimal, the highest first.
fn key_bits(device: &Path) -> Vec<Vec<u64>> {
    let Ok(nodes) = std::fs::read_dir(device.join("input")) else {
        return vec![];
    };
    nodes
        .flatten()
        .filter_map(|n| read(&n.path(), "capabilities/key"))
        .map(|s| {
            s.split_whitespace()
                .rev()
                .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
                .collect()
        })
        .collect()
}

/// What it is, for its icon: from its name if that says it, else from its
/// keys. A mouse often has a keyboard's keys too, for its extra buttons.
fn kind(name: &str, driver: &str, nodes: &[Vec<u64>]) -> BtDeviceKind {
    const BTN_LEFT: usize = 0x110;
    const BTN_TRIGGER: usize = 0x120;
    const BTN_SOUTH: usize = 0x130;
    const LETTERS: [usize; 3] = [16, 30, 44]; // Q, A, Z
    let name = name.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| name.contains(w));
    let has = |n: &Vec<u64>, k: usize| n.get(k / 64).is_some_and(|w| w >> (k % 64) & 1 == 1);
    let any = |k: usize| nodes.iter().any(|n| has(n, k));
    if matches!(driver, "steelseries" | "hid-corsair-void")
        || says(&["headset", "headphone", "earbuds"])
    {
        BtDeviceKind::Headphones
    } else if any(BTN_SOUTH) || any(BTN_TRIGGER) || says(&["controller", "gamepad"]) {
        BtDeviceKind::Controller
    } else if says(&["keyboard"]) {
        BtDeviceKind::Keyboard
    } else if any(BTN_LEFT) || says(&["mouse"]) {
        BtDeviceKind::Mouse
    } else if nodes.iter().any(|n| LETTERS.iter().all(|k| has(n, *k))) {
        BtDeviceKind::Keyboard
    } else if says(&["remote"]) {
        BtDeviceKind::Remote
    } else {
        BtDeviceKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Sysfs(PathBuf);

    impl Sysfs {
        fn new(name: &str) -> Self {
            let d =
                std::env::temp_dir().join(format!("matte-battery-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }

        fn add(&self, supply: &str, driver: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(supply);
            std::fs::create_dir_all(dir.join("device")).unwrap();
            let link = dir.join("device/driver");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(format!("/drivers/{driver}"), link).unwrap();
            for (f, v) in files {
                let p = dir.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, format!("{v}\n")).unwrap();
            }
        }
    }

    impl Drop for Sysfs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_what_each_driver_gives() {
        let s = Sysfs::new("drivers");
        s.add(
            "ps-controller-battery-a0:5a:5e:00:00:03",
            "playstation",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
                ("present", "1"),
                ("capacity", "65"),
                (
                    "device/uevent",
                    "HID_ID=0003:0000054C:00000CE6\nHID_NAME=Sony Interactive Entertainment DualSense Wireless Controller\nHID_UNIQ=a0:5a:5e:00:00:03",
                ),
                ("device/input/input7/capabilities/key", "7fdb000000000000 0 0 0 0"),
            ],
        );
        // A mouse on a receiver, asleep or off.
        s.add(
            "hidpp_battery_0",
            "logitech-hidpp-device",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
                ("online", "0"),
                ("capacity", "40"),
                ("model_name", "MX Master 3"),
                (
                    "device/uevent",
                    "HID_ID=0003:0000046D:00004082\nHID_UNIQ=4082-11-22",
                ),
                // BTN_LEFT, and a keyboard's letters.
                (
                    "device/input/input8/capabilities/key",
                    "1f0000 0 0 0 fffffffffffffffe",
                ),
            ],
        );
        s.add(
            "nintendo_switch_controller_battery_0",
            "nintendo",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Charging"),
                ("capacity_level", "Low"),
                ("device/uevent", "HID_NAME=Pro Controller"),
            ],
        );
        // A laptop's own battery and its charger.
        s.add(
            "BAT0",
            "battery",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("capacity", "5"),
            ],
        );
        s.add("AC", "ac", &[("type", "Mains"), ("online", "1")]);

        let found = read_all(&s.0);
        assert_eq!(found.len(), 3, "the box's own battery isn't a device's");
        let get = |name: &str| found.iter().find(|f| f.battery.name == name).unwrap();

        let ds = get("DualSense Wireless Controller");
        assert_eq!(ds.battery.address.as_deref(), Some("A0:5A:5E:00:00:03"));
        assert_eq!(ds.battery.kind, BtDeviceKind::Controller);
        assert_eq!(ds.battery.level, Some(BatteryLevel::Percent(65)));
        assert!(!ds.tells, "looked at every minute");

        let mx = get("MX Master 3");
        assert_eq!(mx.battery.kind, BtDeviceKind::Mouse);
        assert_eq!(mx.battery.level, None, "off: its last level says nothing");
        assert_eq!(mx.battery.address, None);
        assert!(mx.tells);

        let pro = get("Pro Controller");
        assert_eq!(pro.battery.level, Some(BatteryLevel::Low));
        assert!(pro.battery.charging);
    }

    #[test]
    fn two_batteries_of_one_device_are_one() {
        let s = Sysfs::new("two");
        for (n, c) in [("1", "80"), ("2", "30")] {
            s.add(
                &format!("hid-x-battery-{n}"),
                "hid-generic",
                &[
                    ("type", "Battery"),
                    ("scope", "Device"),
                    ("status", "Discharging"),
                    ("capacity", c),
                    ("device/uevent", "HID_NAME=Keys\nHID_UNIQ=serial"),
                ],
            );
        }
        let found = read_all(&s.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].battery.level, Some(BatteryLevel::Percent(30)));
    }

    #[test]
    fn made_up_levels_are_unknown() {
        // hid-playstation before the first report, then on errors.
        assert_eq!(level("Unknown", Some("100"), None), None);
        assert_eq!(level("Unknown", Some("0"), None), None);
        assert_eq!(level("Not charging", Some("0"), None), None);
        assert_eq!(level("Discharging", None, Some("Unknown")), None);
        assert_eq!(
            level("Discharging", Some("0"), None),
            Some(BatteryLevel::Percent(0))
        );
    }
}
