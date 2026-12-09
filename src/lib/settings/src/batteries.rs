//! The batteries of connected devices, as Quick settings, Home and Settings
//! show them, and when to say one is running low (decision 0036).

use std::collections::{HashMap, HashSet};
use matte_ipc::{Battery, BatteryLevel, BtDeviceKind, BtStatus};

/// Low, then almost empty: at or under these, in percent.
pub const LOW: u8 = 20;
pub const ALMOST_EMPTY: u8 = 10;
/// How far above its limit a level must come back before it can be said to
/// be low again: levels go up and down a little by themselves.
const MARGIN: u8 = 5;

/// Every connected device that may have a battery, the emptiest first (its
/// level is `None` while unknown). `bt`: what BlueZ knows; `kernel`: devd's
/// list. A Bluetooth controller is in both: it is listed once.
pub fn merged(bt: Option<&BtStatus>, kernel: &[Battery]) -> Vec<Battery> {
    let mut out = kernel.to_vec();
    for d in bt.iter().flat_map(|b| &b.devices) {
        let same = |b: &&mut Battery| {
            b.address
                .as_ref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&d.address))
        };
        // A level BlueZ gives comes from the battery service, in percent;
        // the driver's can be a rough one.
        let level = d
            .battery
            .filter(|_| d.connected)
            .map(|p| BatteryLevel::Percent(p.min(100)));
        match out.iter_mut().find(same) {
            // Its name and kind also when it is plugged in over USB.
            Some(b) => {
                b.name = d.name.clone();
                b.kind = d.kind;
                b.level = level.or(b.level);
            }
            None if d.connected => out.push(Battery {
                id: d.address.to_uppercase(),
                name: d.name.clone(),
                kind: d.kind,
                address: Some(d.address.to_uppercase()),
                level,
                charging: false,
            }),
            None => {}
        }
    }
    out.sort_by(|a, b| {
        let rank = |x: &Battery| x.level.map_or(101, BatteryLevel::percent);
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Running low, and nobody is doing anything about it.
pub fn is_low(b: &Battery) -> bool {
    !b.charging && b.level.is_some_and(|l| severity(l) > 0)
}

/// 0 fine, 1 low, 2 almost empty.
fn severity(l: BatteryLevel) -> u8 {
    match l.percent() {
        p if p <= ALMOST_EMPTY => 2,
        p if p <= LOW => 1,
        _ => 0,
    }
}

/// What to tell the viewer about a battery.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// The device connected and this is its level.
    Level(String),
    /// It should be charged: worth keeping in the notifications.
    Warning(String),
}

/// What was already said, so that it is said once.
#[derive(Debug, Default)]
pub struct Watch {
    /// Devices there now whose level was said, or that were there first.
    greeted: HashSet<String>,
    /// How low each was said to be. Kept while a device is away: switching
    /// it off and on again isn't news.
    warned: HashMap<String, u8>,
}

impl Watch {
    /// The batteries are now `list` (from `merged`). `first`: it is the
    /// first one a service gave, with devices that didn't just connect.
    pub fn update(&mut self, list: &[Battery], first: bool) -> Vec<News> {
        self.greeted.retain(|id| list.iter().any(|b| b.id == *id));
        let mut news = Vec::new();
        for b in list {
            if first {
                self.greeted.insert(b.id.clone());
            }
            let Some(level) = b.level else { continue };
            let new = self.greeted.insert(b.id.clone());
            let said = self.warned.get(&b.id).copied().unwrap_or(0);
            let now = if b.charging { 0 } else { severity(level) };
            if now > said {
                self.warned.insert(b.id.clone(), now);
                news.push(News::Warning(warning(b, level, now)));
                continue;
            }
            let p = level.percent();
            let keep = match said {
                _ if b.charging || p > LOW + MARGIN => 0,
                2 if p > ALMOST_EMPTY + MARGIN => 1,
                s => s,
            };
            if keep == 0 {
                self.warned.remove(&b.id);
            } else {
                self.warned.insert(b.id.clone(), keep);
            }
            if new {
                news.push(News::Level(format!(
                    "{} · battery {}",
                    b.name,
                    level.label().to_lowercase()
                )));
            }
        }
        news
    }
}

fn warning(b: &Battery, level: BatteryLevel, severity: u8) -> String {
    let percent = match level {
        BatteryLevel::Percent(p) => format!(" ({p}%)"),
        _ => String::new(),
    };
    if severity == 2 {
        format!("{}: battery almost empty{percent}. Charge it soon.", b.name)
    } else {
        format!("{}: battery low{percent}", b.name)
    }
}

/// Made-up devices for headless screenshots, of every kind of level.
pub fn demo() -> Vec<Battery> {
    use BatteryLevel::*;
    use BtDeviceKind::*;
    [
        (
            "DualSense Wireless Controller",
            Controller,
            Percent(15),
            false,
        ),
        ("WH-1000XM4", Headphones, Percent(60), false),
        ("MX Master 3", Mouse, Percent(5), true),
        ("Pro Controller", Controller, Normal, false),
        ("Magic Keyboard", Keyboard, Percent(92), false),
    ]
    .into_iter()
    .map(|(name, kind, level, charging)| Battery {
        id: name.into(),
        name: name.into(),
        kind,
        address: None,
        level: Some(level),
        charging,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use matte_ipc::BtDevice;

    const PAD: &str = "A0:5A:5E:00:00:03";

    fn battery(level: Option<BatteryLevel>, charging: bool) -> Battery {
        Battery {
            id: PAD.into(),
            name: "Pad".into(),
            kind: BtDeviceKind::Controller,
            address: Some(PAD.into()),
            level,
            charging,
        }
    }

    fn at(p: u8) -> Vec<Battery> {
        vec![battery(Some(BatteryLevel::Percent(p)), false)]
    }

    fn bt(connected: bool, percent: Option<u8>) -> BtStatus {
        BtStatus {
            devices: vec![BtDevice {
                address: PAD.to_lowercase(),
                name: "My pad".into(),
                kind: BtDeviceKind::Controller,
                paired: true,
                connected,
                busy: false,
                rssi: None,
                battery: percent,
                audio: false,
                profiles: vec![],
            }],
            ..Default::default()
        }
    }

    fn warnings(news: Vec<News>) -> Vec<String> {
        news.into_iter()
            .filter_map(|n| match n {
                News::Warning(t) => Some(t),
                News::Level(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_device_both_know_is_listed_once() {
        let kernel = vec![battery(Some(BatteryLevel::Percent(53)), true)];
        let l = merged(Some(&bt(true, Some(60))), &kernel);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].name, "My pad");
        assert_eq!(l[0].level, Some(BatteryLevel::Percent(60)), "BlueZ's level");
        assert!(l[0].charging, "which only the kernel knows");
        // BlueZ gives none (a DualSense): the kernel's.
        let l = merged(Some(&bt(true, None)), &kernel);
        assert_eq!(l[0].level, Some(BatteryLevel::Percent(53)));
        // Over USB: BlueZ's last level is old.
        let l = merged(Some(&bt(false, Some(60))), &kernel);
        assert_eq!(l[0].level, Some(BatteryLevel::Percent(53)));
        // Paired and away: not there.
        assert!(merged(Some(&bt(false, Some(60))), &[]).is_empty());
    }

    #[test]
    fn each_limit_is_said_once() {
        let mut w = Watch::default();
        assert!(w.update(&at(50), true).is_empty(), "there at boot");
        assert_eq!(
            warnings(w.update(&at(20), false)),
            ["Pad: battery low (20%)"]
        );
        assert!(w.update(&at(15), false).is_empty());
        assert!(w.update(&at(22), false).is_empty(), "a little up");
        assert!(w.update(&at(19), false).is_empty(), "and down again");
        assert_eq!(
            warnings(w.update(&at(10), false)),
            ["Pad: battery almost empty (10%). Charge it soon."]
        );
        assert!(w.update(&at(5), false).is_empty());
        // Off and on again: its level, not another warning.
        assert!(w.update(&[], false).is_empty());
        assert_eq!(
            w.update(&at(5), false),
            [News::Level("Pad · battery 5%".into())]
        );
    }

    #[test]
    fn charging_starts_over() {
        let mut w = Watch::default();
        assert_eq!(warnings(w.update(&at(5), true)).len(), 1, "only the worse");
        let charging = [battery(Some(BatteryLevel::Percent(5)), true)];
        assert!(!is_low(&charging[0]));
        assert!(w.update(&charging, false).is_empty());
        assert_eq!(warnings(w.update(&at(8), false)).len(), 1);
    }

    #[test]
    fn a_new_device_says_its_level_once_it_is_known() {
        let mut w = Watch::default();
        w.update(&[], true);
        assert!(w.update(&[battery(None, false)], false).is_empty());
        assert_eq!(
            w.update(&at(65), false),
            [News::Level("Pad · battery 65%".into())]
        );
        // A mouse that sleeps and wakes stays there, its level unknown
        // meanwhile.
        assert!(w.update(&[battery(None, false)], false).is_empty());
        assert!(w.update(&at(64), false).is_empty());
    }

    #[test]
    fn devices_without_a_percentage() {
        let mut w = Watch::default();
        let low = [battery(Some(BatteryLevel::Low), false)];
        assert_eq!(warnings(w.update(&low, true)), ["Pad: battery low"]);
        let critical = [battery(Some(BatteryLevel::Critical), false)];
        assert_eq!(
            warnings(w.update(&critical, false)),
            ["Pad: battery almost empty. Charge it soon."]
        );
    }
}
