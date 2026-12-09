//! The pairing agent: BlueZ asks it to confirm, and the viewer answers on screen.

use super::*;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub(super) enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

pub(super) struct Agent {
    pub(super) shared: Shared,
}

impl Agent {
    /// Only pairings started from the TV are answered.
    pub(super) fn asked(&self, device: &OwnedObjectPath) -> Result<(), AgentError> {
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

    pub(super) fn show(&self, device: &OwnedObjectPath, code: String) {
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
    pub(super) fn release(&self) {}

    /// Legacy pairing: keyboards get a random PIN to type; everything else
    /// (old controllers and headsets) the usual "0000".
    pub(super) fn request_pin_code(&self, device: OwnedObjectPath) -> Result<String, AgentError> {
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

    pub(super) fn display_pin_code(
        &self,
        device: OwnedObjectPath,
        pincode: String,
    ) -> Result<(), AgentError> {
        self.asked(&device)?;
        self.show(&device, pincode);
        Ok(())
    }

    /// The TV has no keypad to type a passkey the device shows.
    pub(super) fn request_passkey(&self, device: OwnedObjectPath) -> Result<u32, AgentError> {
        self.asked(&device)?;
        Err(AgentError::Rejected(
            "can't type a passkey on the TV".into(),
        ))
    }

    pub(super) fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        if self.asked(&device).is_ok() && entered == 0 {
            self.show(&device, format!("{passkey:06}"));
        }
    }

    /// Numeric comparison and "just works": accepted for pairings the user
    /// started (the TV has nothing to compare a number on).
    pub(super) fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        _passkey: u32,
    ) -> Result<(), AgentError> {
        self.asked(&device)
    }

    pub(super) fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), AgentError> {
        self.asked(&device)
    }

    /// A profile connection from a device that isn't trusted: a paired
    /// device with Auto connect off (the others are trusted), allowed only
    /// while the user is connecting it; or a pairing in progress.
    pub(super) fn authorize_service(
        &self,
        device: OwnedObjectPath,
        _uuid: String,
    ) -> Result<(), AgentError> {
        let address: String = bus()
            .and_then(|b| device_prop(&b, &device, "Address"))
            .unwrap_or_default();
        if self.shared.lock().unwrap().manual.contains(&address) {
            Ok(())
        } else {
            self.asked(&device)
        }
    }

    pub(super) fn cancel(&self) {
        log::info!("bt: BlueZ cancelled the pairing question");
        self.shared.lock().unwrap().prompt = None;
        wake();
    }
}

pub(super) fn random() -> u32 {
    let mut b = [0u8; 4];
    unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    u32::from_ne_bytes(b)
}
