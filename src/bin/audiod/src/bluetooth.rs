//! Bluetooth audio outputs: headphones and speakers connected over A2DP.
//!
//! bluez-alsa (`bluealsa -p a2dp-source`) runs the A2DP stream: it encodes
//! (SBC) and sends what is played into its ALSA PCM. Each connected device
//! is one of its PCM objects on D-Bus (transport "A2DP-source", mode
//! "sink"), with the codec it agreed with the device, the rate and the
//! delay. The device's name comes from BlueZ.

use tvos_alsa::{FormatCaps, SinkCaps};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

type Props = std::collections::HashMap<String, OwnedValue>;
type Objects = std::collections::HashMap<OwnedObjectPath, std::collections::HashMap<String, Props>>;

fn prop<T: TryFrom<OwnedValue>>(props: &Props, key: &str) -> Option<T> {
    props.get(key).and_then(|v| T::try_from(v.try_clone().ok()?).ok())
}

/// One connected Bluetooth audio device.
#[derive(Debug, Clone, PartialEq)]
pub struct BtOutput {
    pub address: String,
    pub name: String,
    /// The ALSA PCM that plays to it (bluez-alsa's plugin, through `plug`).
    pub pcm: String,
    pub caps: SinkCaps,
}

impl BtOutput {
    pub fn device_id(&self) -> String {
        format!("bt:{}:{}", self.address, self.name)
    }
}

/// "/org/bluez/hci0/dev_00_11_22_33_44_55" → "00:11:22:33:44:55".
pub fn address_of(device_path: &str) -> Option<String> {
    let a = device_path.rsplit('/').next()?.strip_prefix("dev_")?.replace('_', ":");
    (a.len() == 17).then_some(a)
}

/// Bits of a bluez-alsa format id: the lowest byte is the sample width.
fn format_bits(format: u16) -> u32 {
    (format & 0xff) as u32
}

pub fn outputs(bus: &Connection) -> Vec<BtOutput> {
    let objs: Objects = match bus
        .call_method(Some("org.bluealsa"), "/org/bluealsa", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())
        .and_then(|r| r.body().deserialize())
    {
        Ok(o) => o,
        // bluez-alsa not running (yet): no Bluetooth outputs.
        Err(_) => return vec![],
    };
    let mut out: Vec<(u32, BtOutput)> = objs
        .values()
        .filter_map(|ifs| {
            let p = ifs.get("org.bluealsa.PCM1")?;
            let transport: String = prop(p, "Transport")?;
            let mode: String = prop(p, "Mode")?;
            if !transport.starts_with("A2DP") || mode != "sink" {
                return None;
            }
            let device: OwnedObjectPath = prop(p, "Device")?;
            let address = address_of(device.as_str())?;
            let name = bus
                .call_method(Some("org.bluez"), device.as_str(), Some("org.freedesktop.DBus.Properties"), "Get", &("org.bluez.Device1", "Alias"))
                .ok()
                .and_then(|r| r.body().deserialize::<OwnedValue>().ok())
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_else(|| address.clone());
            let channels: u8 = prop(p, "Channels").unwrap_or(2);
            let rate: u32 = prop(p, "Sampling").unwrap_or(48000);
            let codec: String = prop(p, "Codec").unwrap_or_else(|| "SBC".into());
            let delay: u16 = prop(p, "Delay").unwrap_or(0);
            let bits = format_bits(prop(p, "Format").unwrap_or(0x8210));
            let caps = SinkCaps {
                monitor_present: true,
                monitor_name: name.clone(),
                pcm_max_channels: channels as u32,
                pcm_rates: vec![rate],
                formats: vec![FormatCaps { name: codec.clone(), channels: channels as u32, rates: vec![rate], bits: vec![bits], max_kbps: None }],
                connection: "Bluetooth".into(),
                latency_ms: (delay > 0).then_some((delay as u32 + 5) / 10),
                card: "bluez-alsa".into(),
                chip: Some(format!("A2DP · {codec}")),
                ..Default::default()
            };
            let seq: u32 = prop(p, "Sequence").unwrap_or(0);
            Some((seq, BtOutput { pcm: format!("bluealsa:DEV={address},PROFILE=a2dp"), address, name, caps }))
        })
        .collect();
    // In the order they connected.
    out.sort_by_key(|(seq, _)| *seq);
    out.into_iter().map(|(_, o)| o).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_bluez_path() {
        assert_eq!(address_of("/org/bluez/hci0/dev_00_1B_66_AA_BB_CC").as_deref(), Some("00:1B:66:AA:BB:CC"));
        assert_eq!(address_of("/org/bluez/hci0"), None);
    }

    #[test]
    fn sample_width() {
        assert_eq!(format_bits(0x8210), 16); // S16_LE
        assert_eq!(format_bits(0x8418), 24); // S24_LE
    }
}
