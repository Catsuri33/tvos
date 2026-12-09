//! Connecting known devices again when they come back.

use super::*;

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
pub(super) fn auto_connect(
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
