//! Bluetooth audio outputs: headphones and speakers connected over A2DP.
//!
//! bluez-alsa (`bluealsa -p a2dp-source`) runs the A2DP stream: it encodes
//! (SBC) and sends what is played into its ALSA PCM. Each connected device
//! is one of its PCM objects on D-Bus (transport "A2DP-source", mode
//! "sink"), with the codec it agreed with the device, the rate and the
//! delay. The device's name comes from BlueZ.
//!
//! Codecs (decision 0021): bluez-alsa runs the ones `bluetooth.toml`
//! lists; each device's own takes come from `GetCodecs`. The device's Codec
//! setting, or Auto (the first in the policy's order it takes), is applied
//! with `SelectCodec`: once per device and target, so a device that refuses
//! one isn't asked again until its setting changes or it reconnects.

use std::collections::HashMap;
use matte_alsa::{FormatCaps, SinkCaps};
use matte_dbus::{get_prop, prop, Objects};
use matte_policy::BluetoothPolicy;
use matte_settings::Settings;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

/// One connected Bluetooth audio device.
#[derive(Debug, Clone, PartialEq)]
pub struct BtOutput {
    pub address: String,
    pub name: String,
    /// The ALSA PCM that plays to it (bluez-alsa's plugin, through `plug`).
    pub pcm: String,
    pub caps: SinkCaps,
    /// bluez-alsa's PCM object.
    pub path: String,
    /// The codec in use, and every one it takes (in the policy's order).
    pub codec: String,
    pub codecs: Vec<String>,
}

impl BtOutput {
    pub fn device_id(&self) -> String {
        format!("bt:{}:{}", self.address, self.name)
    }
}

/// "/org/bluez/hci0/dev_00_11_22_33_44_55" → "00:11:22:33:44:55".
pub fn address_of(device_path: &str) -> Option<String> {
    let a = device_path
        .rsplit('/')
        .next()?
        .strip_prefix("dev_")?
        .replace('_', ":");
    (a.len() == 17).then_some(a)
}

/// Bits of a bluez-alsa format id: the lowest byte is the sample width.
fn format_bits(format: u16) -> u32 {
    (format & 0xff) as u32
}

/// The codecs a PCM can switch to (bluez-alsa's `GetCodecs`: `a{sa{sv}}`,
/// codec name → its capabilities).
fn codecs_of(bus: &Connection, path: &str) -> Vec<String> {
    match bus
        .call_method(
            Some("org.bluealsa"),
            path,
            Some("org.bluealsa.PCM1"),
            "GetCodecs",
            &(),
        )
        .and_then(|r| {
            r.body()
                .deserialize::<HashMap<String, HashMap<String, OwnedValue>>>()
        }) {
        Ok(m) => m.into_keys().collect(),
        Err(e) => {
            // A stream being removed (the device leaving) has no PCM1
            // any more: its codec in use stands for the list.
            log::debug!("bluetooth: {path}: can't read its codecs: {e}");
            vec![]
        }
    }
}

/// `codecs` (with `current` among them) in the policy's order; any it
/// doesn't list last.
fn ordered(
    mut codecs: Vec<String>,
    current: &str,
    policy: Option<&BluetoothPolicy>,
) -> Vec<String> {
    if !codecs.iter().any(|c| c.eq_ignore_ascii_case(current)) {
        codecs.push(current.to_string());
    }
    let rank = |c: &String| {
        policy
            .and_then(|p| p.codecs.iter().position(|x| x.eq_ignore_ascii_case(c)))
            .unwrap_or(usize::MAX)
    };
    codecs.sort_by_key(rank);
    codecs.dedup();
    codecs
}

/// The outputs among bluez-alsa's objects (`objs`, kept by a follower);
/// device names are asked from BlueZ on `bus`.
pub fn outputs(
    bus: &Connection,
    objs: &Objects,
    policy: Option<&BluetoothPolicy>,
) -> Vec<BtOutput> {
    let mut out: Vec<(u32, BtOutput)> = objs
        .iter()
        .filter_map(|(path, ifs)| {
            let p = ifs.get("org.bluealsa.PCM1")?;
            let transport: String = prop(p, "Transport")?;
            let mode: String = prop(p, "Mode")?;
            if !transport.starts_with("A2DP") || mode != "sink" {
                return None;
            }
            let device: OwnedObjectPath = prop(p, "Device")?;
            let address = address_of(device.as_str())?;
            let name: String = get_prop(
                bus,
                "org.bluez",
                device.as_str(),
                "org.bluez.Device1",
                "Alias",
            )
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
                formats: vec![FormatCaps {
                    name: codec.clone(),
                    channels: channels as u32,
                    rates: vec![rate],
                    bits: vec![bits],
                    max_kbps: None,
                }],
                connection: "Bluetooth".into(),
                latency_ms: (delay > 0).then_some((delay as u32 + 5) / 10),
                card: "bluez-alsa".into(),
                chip: Some(format!("A2DP · {codec}")),
                ..Default::default()
            };
            let seq: u32 = prop(p, "Sequence").unwrap_or(0);
            let codecs = ordered(codecs_of(bus, path.as_str()), &codec, policy);
            Some((
                seq,
                BtOutput {
                    pcm: format!("bluealsa:DEV={address},PROFILE=a2dp"),
                    address,
                    name,
                    caps,
                    path: path.to_string(),
                    codec,
                    codecs,
                },
            ))
        })
        .collect();
    // In the order they connected.
    out.sort_by_key(|(seq, _)| *seq);
    out.into_iter().map(|(_, o)| o).collect()
}

/// The codec a device should use: its setting if it takes it, else Auto.
pub fn wanted(o: &BtOutput, settings: &Settings, policy: Option<&BluetoothPolicy>) -> String {
    let chosen = settings
        .audio_devices
        .get(&o.device_id())
        .and_then(|d| d.codec.clone());
    chosen
        .and_then(|c| {
            o.codecs
                .iter()
                .find(|x| x.eq_ignore_ascii_case(&c))
                .cloned()
        })
        .or_else(|| policy.and_then(|p| p.auto_codec(&o.codecs).cloned()))
        .unwrap_or_else(|| o.codec.clone())
}

/// Switch each device to the codec it should use. `asked`: the codec last
/// asked of each PCM, so a refusal isn't asked again and again.
pub fn apply_codecs(
    bus: &Connection,
    outs: &[BtOutput],
    settings: &Settings,
    policy: Option<&BluetoothPolicy>,
    asked: &mut HashMap<String, String>,
) {
    asked.retain(|path, _| outs.iter().any(|o| &o.path == path));
    for o in outs {
        let want = wanted(o, settings, policy);
        if want.eq_ignore_ascii_case(&o.codec) || asked.get(&o.path) == Some(&want) {
            continue;
        }
        asked.insert(o.path.clone(), want.clone());
        let props: HashMap<String, OwnedValue> = HashMap::new();
        match bus.call_method(
            Some("org.bluealsa"),
            o.path.as_str(),
            Some("org.bluealsa.PCM1"),
            "SelectCodec",
            &(want.as_str(), props),
        ) {
            Ok(_) => log::info!("bluetooth: {} now {want} (was {})", o.name, o.codec),
            Err(e) => log::warn!(
                "bluetooth: {} won't take {want}: {e}; keeping {}",
                o.name,
                o.codec
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_bluez_path() {
        assert_eq!(
            address_of("/org/bluez/hci0/dev_00_1B_66_AA_BB_CC").as_deref(),
            Some("00:1B:66:AA:BB:CC")
        );
        assert_eq!(address_of("/org/bluez/hci0"), None);
    }

    #[test]
    fn codecs_in_the_policy_order() {
        let p = BluetoothPolicy {
            codecs: vec!["LDAC".into(), "aptX".into(), "AAC".into(), "SBC".into()],
            ldac_quality: matte_policy::LdacQuality::Adaptive,
            profiles: vec!["a2dp-source".into()],
        };
        assert_eq!(
            ordered(vec!["AAC".into(), "aptX".into()], "SBC", Some(&p)),
            vec!["aptX", "AAC", "SBC"]
        );
        assert_eq!(ordered(vec![], "SBC", None), vec!["SBC"]);
    }

    #[test]
    fn sample_width() {
        assert_eq!(format_bits(0x8210), 16); // S16_LE
        assert_eq!(format_bits(0x8418), 24); // S24_LE
    }
}
