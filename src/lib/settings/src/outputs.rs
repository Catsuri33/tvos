//! The audio devices the viewer can pick, as Quick settings and Settings >
//! Sound list them.

use crate::Settings;
use matte_ipc::{AudioOutput, AudioStatus, BtStatus};

/// An audio device: (id, name, its output while connected).
pub type Device<'a> = (String, String, Option<&'a AudioOutput>);

/// Every audio device the box knows and the user hasn't disabled: the
/// connected ones (in use first), then the remembered ones that aren't
/// plugged in, by name.
pub fn device_list<'a>(s: &Settings, audio: Option<&'a AudioStatus>) -> Vec<Device<'a>> {
    let mut list = all_devices(s, audio);
    list.retain(|d| !s.audio_device_disabled(&d.0));
    list
}

/// The audio devices the user disabled, in the same order.
pub fn disabled_list<'a>(s: &Settings, audio: Option<&'a AudioStatus>) -> Vec<Device<'a>> {
    let mut list = all_devices(s, audio);
    list.retain(|d| s.audio_device_disabled(&d.0));
    list
}

fn all_devices<'a>(s: &Settings, audio: Option<&'a AudioStatus>) -> Vec<Device<'a>> {
    let mut out: Vec<Device> = Vec::new();
    if let Some(a) = audio {
        let mut outs: Vec<&AudioOutput> = a.outputs.iter().collect();
        outs.sort_by_key(|o| a.active.as_ref() != Some(&o.id));
        for o in outs {
            out.push((o.id.clone(), s.audio_name(&o.id, &o.name), Some(o)));
        }
    }
    let mut unplugged: Vec<Device> = s
        .audio_devices
        .iter()
        .filter(|(id, _)| !out.iter().any(|o| &o.0 == *id))
        .map(|(id, d)| {
            (
                id.clone(),
                d.display_name.clone().unwrap_or_else(|| d.name.clone()),
                None,
            )
        })
        .collect();
    unplugged.sort_by(|a, b| a.1.cmp(&b.1));
    out.extend(unplugged);
    out
}

/// The Bluetooth address in an audio device id ("bt:AA:BB:CC:DD:EE:FF:Name",
/// as audiod makes them); None for other devices.
pub fn bt_address(id: &str) -> Option<&str> {
    let a = id.strip_prefix("bt:")?.get(..17)?;
    (a.bytes().enumerate().all(|(i, b)| {
        if i % 3 == 2 {
            b == b':'
        } else {
            b.is_ascii_hexdigit()
        }
    }))
    .then_some(a)
}

/// A Bluetooth audio device that isn't connected, picked as the audio
/// output: Ok if btd can be asked to connect it (paired, Bluetooth on),
/// else why not. None for other devices.
pub fn bt_connectable(s: &Settings, bt: Option<&BtStatus>, id: &str) -> Option<Result<(), String>> {
    let address = bt_address(id)?;
    Some(
        if !s.bluetooth_enabled
            || !bt
                .and_then(|b| b.adapter.as_ref())
                .is_some_and(|a| a.powered)
        {
            Err("Not connected, and Bluetooth is off.".into())
        } else if !bt
            .and_then(|b| b.devices.iter().find(|d| d.address == address))
            .is_some_and(|d| d.paired)
        {
            Err("Not paired any more. Pair it again in Remotes & devices.".into())
        } else {
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{bt_address, device_list, disabled_list};
    use crate::{AudioDevice, Settings};

    #[test]
    fn disabled_devices_are_listed_apart() {
        let mut s = Settings::default();
        s.audio_devices.insert(
            "analog:jack".into(),
            AudioDevice {
                name: "Headphone jack".into(),
                disabled: true,
                ..Default::default()
            },
        );
        s.audio_devices.insert(
            "usb:1".into(),
            AudioDevice {
                name: "Headset".into(),
                ..Default::default()
            },
        );
        let names = |l: Vec<super::Device>| l.into_iter().map(|d| d.1).collect::<Vec<_>>();
        assert_eq!(names(device_list(&s, None)), ["Headset"]);
        assert_eq!(names(disabled_list(&s, None)), ["Headphone jack"]);
        assert!(
            !toml::to_string(&s.audio_devices["usb:1"])
                .unwrap()
                .contains("disabled"),
            "not written while false"
        );
    }

    #[test]
    fn bluetooth_audio_ids() {
        assert_eq!(
            bt_address("bt:00:AA:01:01:00:01:Matte Test Speaker"),
            Some("00:AA:01:01:00:01")
        );
        assert_eq!(
            bt_address("bt:00:AA:01:01:00:01:JBL#2"),
            Some("00:AA:01:01:00:01")
        );
        assert_eq!(bt_address("usb:1234:5678:QEMU USB Audio"), None);
        assert_eq!(bt_address("bt:short"), None);
    }
}
