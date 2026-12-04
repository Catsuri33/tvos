//! The audio devices the viewer can pick, as Quick settings and Settings >
//! Sound list them.

use crate::Settings;
use tvos_ipc::{AudioOutput, AudioStatus, BtStatus};

/// Every audio device the box knows: the connected ones (in use first),
/// then the remembered ones that aren't plugged in, by name. (id, name,
/// its output while connected).
pub fn device_list<'a>(s: &Settings, audio: Option<&'a AudioStatus>) -> Vec<(String, String, Option<&'a AudioOutput>)> {
    let mut out: Vec<(String, String, Option<&AudioOutput>)> = Vec::new();
    if let Some(a) = audio {
        let mut outs: Vec<&AudioOutput> = a.outputs.iter().collect();
        outs.sort_by_key(|o| a.active.as_ref() != Some(&o.id));
        for o in outs {
            out.push((o.id.clone(), s.audio_name(&o.id, &o.name), Some(o)));
        }
    }
    let mut unplugged: Vec<(String, String, Option<&AudioOutput>)> = s
        .audio_devices
        .iter()
        .filter(|(id, _)| !out.iter().any(|o| &o.0 == *id))
        .map(|(id, d)| (id.clone(), d.display_name.clone().unwrap_or_else(|| d.name.clone()), None))
        .collect();
    unplugged.sort_by(|a, b| a.1.cmp(&b.1));
    out.extend(unplugged);
    out
}

/// The Bluetooth address in an audio device id ("bt:AA:BB:CC:DD:EE:FF:Name",
/// as audiod makes them); None for other devices.
pub fn bt_address(id: &str) -> Option<&str> {
    let a = id.strip_prefix("bt:")?.get(..17)?;
    (a.bytes().enumerate().all(|(i, b)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() })).then_some(a)
}

/// A Bluetooth audio device that isn't connected, picked as the audio
/// output: Ok if btd can be asked to connect it (paired, Bluetooth on),
/// else why not. None for other devices.
pub fn bt_connectable(s: &Settings, bt: Option<&BtStatus>, id: &str) -> Option<Result<(), String>> {
    let address = bt_address(id)?;
    Some(if !s.bluetooth_enabled || !bt.and_then(|b| b.adapter.as_ref()).is_some_and(|a| a.powered) {
        Err("Not connected, and Bluetooth is off.".into())
    } else if !bt.and_then(|b| b.devices.iter().find(|d| d.address == address)).is_some_and(|d| d.paired) {
        Err("Not paired any more. Pair it again in Remotes & devices.".into())
    } else {
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::bt_address;

    #[test]
    fn bluetooth_audio_ids() {
        assert_eq!(bt_address("bt:00:AA:01:01:00:01:TVOS Test Speaker"), Some("00:AA:01:01:00:01"));
        assert_eq!(bt_address("bt:00:AA:01:01:00:01:JBL#2"), Some("00:AA:01:01:00:01"));
        assert_eq!(bt_address("usb:1234:5678:QEMU USB Audio"), None);
        assert_eq!(bt_address("bt:short"), None);
    }
}
