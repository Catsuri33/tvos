//! Which profiles a device uses, as the settings say.

use super::*;

/// Each connected paired device's profiles as its page says
/// (`bt_profiles_off`): the ones switched off are disconnected whenever it
/// connects (BlueZ connects everything a device offers), and connected
/// again when switched back on. `applied`: what was done for each device
/// this connection, so nothing is asked twice.
pub(super) fn apply_profiles(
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
