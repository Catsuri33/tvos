//! What the shell asks: scan, pair, connect, forget.

use super::*;

/// What a failed BlueZ call means for the user. A failure with no plain
/// words of its own shows its reason only with error details on (decision
/// 0062).
pub(super) fn bluez_error(e: &zbus::Error) -> String {
    let name = match e {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        other => {
            log::warn!("bt: {other}");
            return format!("Bluetooth couldn't do that{}.", matte_settings::why(other));
        }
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
        other => {
            log::warn!("bt: {other}");
            format!("Bluetooth couldn't do that{}.", matte_settings::why(other))
        }
    }
}

pub(super) fn device_path(objs: &Objects, address: &str) -> Option<(String, String)> {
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

pub(super) fn call(bus: &Bus, path: &str, iface: &str, method: &str) -> zbus::Result<()> {
    bus.call_method(Some(BLUEZ), path, Some(iface), method, &())
        .map(|_| ())
}

pub(super) fn set_prop(
    bus: &Bus,
    path: &str,
    iface: &str,
    name: &str,
    value: Value<'_>,
) -> zbus::Result<()> {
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
pub(super) fn spawn_device_call(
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

pub(super) fn command(shared: &Shared, req: BtRequest) -> Result<(), String> {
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
