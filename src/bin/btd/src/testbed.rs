//! QEMU testbed only: a peer that pairs on its own.

use super::*;

/// QEMU testbed only: the far side of a pairing, on a virtual controller
/// (btvirt). It accepts everything, and is BlueZ's default agent so the
/// questions a pairing raises on that controller come to it (btd's own
/// agent answers for the pairings btd starts).
pub(super) struct TestbedAgent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl TestbedAgent {
    pub(super) fn release(&self) {}
    pub(super) fn request_pin_code(&self, _device: OwnedObjectPath) -> String {
        "0000".into()
    }
    pub(super) fn display_pin_code(&self, _device: OwnedObjectPath, _pincode: String) {}
    pub(super) fn request_passkey(&self, _device: OwnedObjectPath) -> u32 {
        0
    }
    pub(super) fn display_passkey(&self, _device: OwnedObjectPath, _passkey: u32, _entered: u16) {}
    pub(super) fn request_confirmation(&self, _device: OwnedObjectPath, _passkey: u32) {}
    pub(super) fn request_authorization(&self, _device: OwnedObjectPath) {}
    pub(super) fn authorize_service(&self, _device: OwnedObjectPath, _uuid: String) {}
    pub(super) fn cancel(&self) {}
}

/// Make adapter `hci` (a btvirt controller) a speaker anyone can pair
/// with: "Matte Test Speaker", discoverable and pairable. bluez-alsa
/// (`-i <hci> -p a2dp-sink`) gives it the A2DP sink.
pub(super) fn testbed_peer(hci: &str) -> ! {
    let path = format!("/org/bluez/{hci}");
    // D-Bus object paths: letters, digits and underscores only.
    let agent = "/matte/btd/testbed_agent";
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
            let r = set_prop(&bus, &path, i, "Alias", Value::from("Matte Test Speaker"))
                .and_then(|_| set_prop(&bus, &path, i, "Powered", Value::from(true)))
                .and_then(|_| set_prop(&bus, &path, i, "DiscoverableTimeout", Value::from(0u32)))
                .and_then(|_| set_prop(&bus, &path, i, "Discoverable", Value::from(true)))
                .and_then(|_| set_prop(&bus, &path, i, "Pairable", Value::from(true)));
            match r {
                Ok(()) if !ready => {
                    log::info!("testbed: {hci} is \"Matte Test Speaker\", discoverable");
                    ready = true;
                }
                Err(e) => log::warn!("testbed: {hci}: {e}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
