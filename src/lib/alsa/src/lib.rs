//! Audio outputs and the passthrough decision.
//!
//! The kernel exposes the ELD (EDID-Like Data: what the TV or AV receiver can
//! decode) for every HDMI audio pin under `/proc/asound/cardN/eld#C.P`, USB
//! audio devices (headsets, DACs) as cards with a `usbid`, and analog
//! outputs (headphone jack, speakers, line out) through the card's jack
//! controls, see [`analog_outputs`]. We read them,
//! intersect with `policy/audio-formats.toml` and the device's own settings
//! (`matte_settings::AudioDevice`), and decide per stream whether to pass the
//! bitstream through or decode to PCM.

use std::path::{Path, PathBuf};
use matte_policy::AudioPolicy;
use matte_settings::{AudioDevice, SurroundMode};

pub mod ctl;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SinkCaps {
    pub monitor_present: bool,
    pub monitor_name: String,
    /// EDID manufacturer and product codes: with the name, who this sink is.
    pub manufacturer: u32,
    pub product: u32,
    pub pcm_max_channels: u32,
    pub pcm_rates: Vec<u32>,
    /// Bitstream formats, using policy names (ac3, eac3, dts, truehd, dtshd-ma).
    pub bitstreams: Vec<String>,
    /// Everything the device lists, for diagnostics: each format with its
    /// channels, rates and sample sizes.
    pub formats: Vec<FormatCaps>,
    /// Speakers the sink declares ("FL/FR", "LFE", "FC").
    pub speakers: Vec<String>,
    /// "HDMI" or "DisplayPort" for an ELD; "USB", "Analog" otherwise.
    pub connection: String,
    /// Audio latency the sink reports (ELD), in milliseconds.
    pub latency_ms: Option<u32>,
    /// PCM sample formats the device takes ("S16_LE", "S24_3LE").
    pub sample_formats: Vec<String>,
    /// The sound card ("HDA Intel PCH") and the chip on it, if known
    /// ("Realtek ALC269VC", "USB 0bda:4014").
    pub card: String,
    pub chip: Option<String>,
}

/// One format a device takes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormatCaps {
    pub name: String,
    pub channels: u32,
    pub rates: Vec<u32>,
    pub bits: Vec<u32>,
    pub max_kbps: Option<u32>,
}

/// Display names of CTA-861 audio format codes (the kernel's are longer).
fn coding_type_label(code: u32) -> Option<&'static str> {
    Some(match code {
        1 => "LPCM",
        2 => "AC-3",
        3 => "MPEG-1",
        4 => "MP3",
        5 => "MPEG-2",
        6 => "AAC LC",
        7 => "DTS",
        8 => "ATRAC",
        9 => "DSD",
        10 => "E-AC-3",
        11 => "DTS-HD",
        12 => "Dolby TrueHD",
        13 => "DST",
        14 => "WMA Pro",
        _ => return None,
    })
}

/// Numbers after "[0x..]" in an ELD line: "[0xe0000] 16 20 24".
fn bracket_list(v: &str) -> Vec<u32> {
    v.split(']')
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|r| r.parse().ok())
        .collect()
}

fn coding_type_name(code: u32) -> Option<&'static str> {
    // CTA-861 Audio Format Codes.
    match code {
        2 => Some("ac3"),
        7 => Some("dts"),
        10 => Some("eac3"),
        11 => Some("dtshd-ma"),
        12 => Some("truehd"), // MLP
        _ => None,
    }
}

fn hex(v: &str) -> u32 {
    u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).unwrap_or(0)
}

fn bracket_hex(v: &str) -> Option<u32> {
    let inner = v.trim().strip_prefix("[0x")?.split(']').next()?;
    u32::from_str_radix(inner, 16).ok()
}

/// Parse the text form of an ELD as printed by the HDA driver.
pub fn parse_eld(text: &str) -> SinkCaps {
    let mut caps = SinkCaps::default();
    // Per SAD: coding type, its name, channels, rates, bits, max bit rate.
    type Sad = (u32, String, u32, Vec<u32>, Vec<u32>, Option<u32>);
    let mut sads: std::collections::BTreeMap<u32, Sad> = Default::default();
    for line in text.lines() {
        let mut it = line.splitn(2, char::is_whitespace);
        let (Some(key), Some(value)) = (it.next(), it.next()) else {
            continue;
        };
        let value = value.trim();
        match key {
            "monitor_present" => caps.monitor_present = value == "1",
            "monitor_name" => caps.monitor_name = value.to_string(),
            "manufacture_id" => caps.manufacturer = hex(value),
            "product_id" => caps.product = hex(value),
            "connection_type" => caps.connection = value.to_string(),
            "aud_synch_delay" => caps.latency_ms = value.parse().ok().filter(|&ms: &u32| ms > 0),
            "speakers" => {
                caps.speakers = value
                    .split(']')
                    .nth(1)
                    .unwrap_or("")
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            }
            _ => {
                let Some(rest) = key.strip_prefix("sad") else {
                    continue;
                };
                let Some((idx, field)) = rest.split_once('_') else {
                    continue;
                };
                let Ok(idx) = idx.parse::<u32>() else {
                    continue;
                };
                let e = sads.entry(idx).or_default();
                match field {
                    "coding_type" => {
                        e.0 = bracket_hex(value).unwrap_or(0);
                        e.1 = value
                            .split_once("] ")
                            .map(|(_, n)| n.trim().to_string())
                            .unwrap_or_default();
                    }
                    "channels" => e.2 = value.parse().unwrap_or(0),
                    "rates" => e.3 = bracket_list(value),
                    "bits" => e.4 = bracket_list(value),
                    // Bits per second.
                    "max_bitrate" => {
                        e.5 = value
                            .parse::<u32>()
                            .ok()
                            .filter(|&b| b > 0)
                            .map(|b| b / 1000)
                    }
                    _ => {}
                }
            }
        }
    }
    for (coding, label, channels, rates, bits, max_kbps) in sads.into_values() {
        caps.formats.push(FormatCaps {
            name: coding_type_label(coding)
                .map(str::to_string)
                .unwrap_or(label),
            channels,
            rates: rates.clone(),
            bits,
            max_kbps,
        });
        if coding == 1 {
            caps.pcm_max_channels = caps.pcm_max_channels.max(channels);
            for r in rates {
                if !caps.pcm_rates.contains(&r) {
                    caps.pcm_rates.push(r);
                }
            }
        } else if let Some(name) = coding_type_name(coding) {
            if !caps.bitstreams.iter().any(|b| b == name) {
                caps.bitstreams.push(name.to_string());
            }
        }
    }
    caps.pcm_rates.sort_unstable();
    caps
}

/// Formats that can be passed through: listed in policy AND advertised.
pub fn passthrough_formats(policy: &AudioPolicy, caps: &SinkCaps) -> Vec<String> {
    policy
        .passthrough
        .iter()
        .filter(|f| caps.bitstreams.contains(f))
        .cloned()
        .collect()
}

/// Formats that will be passed through to this device: the ones it can
/// take, minus those its settings turn off; none unless Surround is Auto.
pub fn enabled_passthrough(
    policy: &AudioPolicy,
    caps: &SinkCaps,
    dev: &AudioDevice,
) -> Vec<String> {
    if dev.surround != SurroundMode::Auto {
        return vec![];
    }
    passthrough_formats(policy, caps)
        .into_iter()
        .filter(|f| !dev.passthrough_off.contains(f))
        .collect()
}

/// Most PCM channels this device gets: what it and the policy take, 2 for
/// Stereo, else its Channels setting if it takes that many.
pub fn max_channels(policy: &AudioPolicy, caps: &SinkCaps, dev: &AudioDevice) -> u32 {
    let max = policy.max_pcm_channels.min(caps.pcm_max_channels.max(2));
    if dev.surround == SurroundMode::Stereo {
        2
    } else if pcm_channel_choices(policy, caps).contains(&dev.pcm_channels) {
        dev.pcm_channels
    } else {
        max
    }
}

/// The device's PCM format: its LPCM entry (Bluetooth lists its codec).
fn pcm_format(caps: &SinkCaps) -> Option<&FormatCaps> {
    caps.formats
        .iter()
        .find(|f| f.name == "LPCM")
        .or(caps.formats.first())
}

/// Sample rates the device can be set to: the ones it takes that the
/// policy allows (all the policy's when it doesn't say).
pub fn pcm_rate_choices(policy: &AudioPolicy, caps: &SinkCaps) -> Vec<u32> {
    let takes = pcm_format(caps)
        .map(|f| f.rates.as_slice())
        .filter(|r| !r.is_empty())
        .unwrap_or(&caps.pcm_rates);
    policy
        .pcm_rates
        .iter()
        .copied()
        .filter(|r| takes.is_empty() || takes.contains(r))
        .collect()
}

/// Sample sizes the device can be set to: 16, 24 and 32 bits where it
/// takes them; 16 and 24 when it doesn't say (24 is converted for a
/// device that turns out not to take it).
pub fn pcm_bit_choices(caps: &SinkCaps) -> Vec<u32> {
    let takes = pcm_format(caps).map(|f| f.bits.as_slice()).unwrap_or(&[]);
    if takes.is_empty() {
        return vec![16, 24];
    }
    [16, 24, 32]
        .into_iter()
        .filter(|b| takes.contains(b))
        .collect()
}

/// Channel counts the device can be set to: stereo, 5.1 and 7.1 as far as
/// it and the policy go.
pub fn pcm_channel_choices(policy: &AudioPolicy, caps: &SinkCaps) -> Vec<u32> {
    let max = policy.max_pcm_channels.min(caps.pcm_max_channels.max(2));
    [2, 6, 8].into_iter().filter(|&c| c <= max).collect()
}

/// The sample rate the device's settings fix, if it takes it.
pub fn fixed_rate(policy: &AudioPolicy, caps: &SinkCaps, dev: &AudioDevice) -> Option<u32> {
    (dev.pcm_rate != 0 && pcm_rate_choices(policy, caps).contains(&dev.pcm_rate))
        .then_some(dev.pcm_rate)
}

/// The sample size the device's settings fix, if it takes it.
pub fn fixed_bits(caps: &SinkCaps, dev: &AudioDevice) -> Option<u32> {
    (dev.pcm_bits != 0 && pcm_bit_choices(caps).contains(&dev.pcm_bits)).then_some(dev.pcm_bits)
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudioPath {
    /// Send the compressed stream untouched (IEC 61937).
    Passthrough,
    /// Decode and send PCM with this many channels at this rate.
    Pcm { channels: u32, rate: u32 },
}

/// Map an FFmpeg codec name to our policy format name.
pub fn codec_format(codec: &str) -> Option<&'static str> {
    match codec {
        "ac3" => Some("ac3"),
        "eac3" => Some("eac3"),
        "dts" => Some("dts"),
        "truehd" | "mlp" => Some("truehd"),
        "dtshd" | "dts-hd" => Some("dtshd-ma"),
        _ => None,
    }
}

/// Decide how to output one audio stream on a device with these settings.
pub fn decide(
    policy: &AudioPolicy,
    caps: &SinkCaps,
    dev: &AudioDevice,
    codec: &str,
    channels: u32,
    rate: u32,
) -> AudioPath {
    if let Some(fmt) = codec_format(codec) {
        if enabled_passthrough(policy, caps, dev)
            .iter()
            .any(|f| f == fmt)
        {
            return AudioPath::Passthrough;
        }
    }
    let max = max_channels(policy, caps, dev);
    let rate_ok = policy.pcm_rates.contains(&rate)
        && (caps.pcm_rates.is_empty() || caps.pcm_rates.contains(&rate));
    let rate = fixed_rate(policy, caps, dev).unwrap_or(if rate_ok { rate } else { 48000 });
    AudioPath::Pcm {
        channels: channels.clamp(1, max),
        rate,
    }
}

/// One HDMI audio pin with its ELD.
#[derive(Debug, Clone)]
pub struct HdmiPin {
    pub card: u32,
    pub eld_path: PathBuf,
    pub caps: SinkCaps,
}

impl HdmiPin {
    /// Who the sink is, stable across ports and reboots: EDID manufacturer
    /// and product codes plus its name.
    pub fn device_id(&self) -> String {
        format!(
            "hdmi:{:04x}{:04x}:{}",
            self.caps.manufacturer, self.caps.product, self.caps.monitor_name
        )
    }
}

/// A USB audio device that can play sound.
#[derive(Debug, Clone, PartialEq)]
pub struct UsbOutput {
    pub card: u32,
    /// "vendor:product" in hex.
    pub usb_id: String,
    pub name: String,
    pub caps: SinkCaps,
}

impl UsbOutput {
    pub fn device_id(&self) -> String {
        format!("usb:{}:{}", self.usb_id, self.name)
    }
}

/// Short card names from /proc/asound/cards: " 1 [Dock ]: USB-Audio - WD15 Dock".
fn card_names(proc_asound: &Path) -> std::collections::HashMap<u32, String> {
    let text = std::fs::read_to_string(proc_asound.join("cards")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (n, rest) = l.trim_start().split_once(' ')?;
            let name = rest.split_once("]: ")?.1.split_once(" - ")?.1;
            Some((n.parse().ok()?, name.trim().to_string()))
        })
        .collect()
}

/// The playback side of a USB audio card's `stream0`: channels and rates.
pub fn parse_usb_stream(text: &str) -> Option<SinkCaps> {
    let playback = text.split("\nPlayback:").nth(1)?;
    let playback = playback.split("\nCapture:").next().unwrap_or(playback);
    let mut caps = SinkCaps {
        monitor_present: true,
        connection: "USB".into(),
        ..Default::default()
    };
    for line in playback.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("Format:") {
            let f = v.trim().to_string();
            if !caps.sample_formats.contains(&f) {
                caps.sample_formats.push(f);
            }
        } else if let Some(v) = line.strip_prefix("Channels:") {
            caps.pcm_max_channels = caps.pcm_max_channels.max(v.trim().parse().unwrap_or(0));
        } else if let Some(v) = line.strip_prefix("Rates:") {
            for r in v.split(',').filter_map(|r| r.trim().parse().ok()) {
                if !caps.pcm_rates.contains(&r) {
                    caps.pcm_rates.push(r);
                }
            }
        }
    }
    caps.pcm_rates.sort_unstable();
    let mut bits: Vec<u32> = caps
        .sample_formats
        .iter()
        .filter_map(|f| sample_bits(f))
        .collect();
    bits.sort_unstable();
    bits.dedup();
    caps.formats = vec![FormatCaps {
        name: "LPCM".into(),
        channels: caps.pcm_max_channels,
        rates: caps.pcm_rates.clone(),
        bits,
        max_kbps: None,
    }];
    (caps.pcm_max_channels > 0).then_some(caps)
}

/// Bits of an ALSA sample format: "S24_3LE" → 24.
fn sample_bits(format: &str) -> Option<u32> {
    let digits: String = format
        .trim_start_matches(['S', 'U'])
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// An HD-Audio codec's name and the rates and sample sizes of its first
/// audio output, from /proc/asound/cardN/codec#M.
pub fn parse_hda_codec(text: &str) -> (Option<String>, Vec<u32>, Vec<u32>) {
    let name = text
        .lines()
        .find_map(|l| l.strip_prefix("Codec:"))
        .map(|n| n.trim().to_string());
    let mut in_output = false;
    let (mut rates, mut bits) = (Vec::new(), Vec::new());
    for line in text.lines() {
        if line.starts_with("Node ") {
            if !rates.is_empty() {
                break;
            }
            in_output = line.contains("Audio Output");
        } else if in_output {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("rates ") {
                rates = v
                    .split(':')
                    .nth(1)
                    .unwrap_or("")
                    .split_whitespace()
                    .filter_map(|r| r.parse().ok())
                    .collect();
            } else if let Some(v) = l.strip_prefix("bits ") {
                bits = v
                    .split(':')
                    .nth(1)
                    .unwrap_or("")
                    .split_whitespace()
                    .filter_map(|r| r.parse().ok())
                    .collect();
            }
        }
    }
    (name, rates, bits)
}

/// Find every USB audio device with a playback stream.
pub fn usb_outputs(proc_asound: &Path) -> Vec<UsbOutput> {
    let names = card_names(proc_asound);
    let mut out = Vec::new();
    let Ok(cards) = std::fs::read_dir(proc_asound) else {
        return out;
    };
    for card in cards.flatten() {
        let name = card.file_name().to_string_lossy().into_owned();
        let Some(n) = name.strip_prefix("card").and_then(|n| n.parse().ok()) else {
            continue;
        };
        let Ok(usb_id) = std::fs::read_to_string(card.path().join("usbid")) else {
            continue;
        };
        let Some(mut caps) = std::fs::read_to_string(card.path().join("stream0"))
            .ok()
            .and_then(|t| parse_usb_stream(&t))
        else {
            continue;
        };
        let name = names.get(&n).cloned().unwrap_or_else(|| "USB audio".into());
        let usb_id = usb_id.trim().to_string();
        caps.card = name.clone();
        caps.chip = Some(format!("USB {usb_id}"));
        out.push(UsbOutput {
            card: n,
            usb_id,
            name,
            caps,
        });
    }
    out.sort_by_key(|o| o.card);
    out
}

/// An analog output of an HD-Audio card: the headphone jack, the built-in
/// speakers, a line out.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalogOutput {
    pub card: u32,
    /// The card's short id (/proc/asound/cardN/id, e.g. "PCH").
    pub card_id: String,
    /// The jack, as the kernel names it without " Jack" ("Headphone",
    /// "Speaker", "Line Out", "Headphone Front"); empty for a card without
    /// jack sensing.
    pub jack: String,
    pub name: String,
    /// Something is plugged in (speakers: no headphones are, since the
    /// codec mutes the speakers while they are).
    pub connected: bool,
}

impl AnalogOutput {
    /// Every headset in the same jack shares one identity: a jack can't
    /// tell them apart.
    pub fn device_id(&self) -> String {
        format!(
            "analog:{}:{}",
            self.card_id,
            if self.jack.is_empty() {
                "out"
            } else {
                &self.jack
            }
        )
    }
}

/// Mixer controls that carry analog playback (the HDMI codec on the same
/// card has none of these).
const ANALOG_MIXER: &[&str] = &[
    "Master",
    "Headphone",
    "Speaker",
    "Line Out",
    "Front",
    "Bass Speaker",
    "PCM",
];

fn is_output_jack(name: &str) -> bool {
    name.ends_with(" Jack")
        && !name.contains("HDMI")
        && !name.contains("DP")
        && !name.contains("Mic")
        && (name.contains("Headphone") || name.contains("Speaker") || name.contains("Line Out"))
}

/// What the user calls a jack.
fn jack_label(jack: &str) -> String {
    match jack {
        "Headphone" => "Headphones".into(),
        "Headphone Front" | "Front Headphone" => "Front headphones".into(),
        "Speaker" => "Speakers".into(),
        "Line Out" => "Line out".into(),
        "Line Out Front" | "Front Line Out" => "Front line out".into(),
        "Dock Headphone" => "Dock headphones".into(),
        other => other.to_string(),
    }
}

/// Analog outputs from a card's controls: (name, iface, value of a jack
/// control). Pure, so it can be tested without hardware.
pub fn analog_from_controls(
    card: u32,
    card_id: &str,
    controls: &[(String, i32, bool)],
) -> Vec<AnalogOutput> {
    let has_analog = controls.iter().any(|(n, iface, _)| {
        *iface == ctl::IFACE_MIXER
            && ANALOG_MIXER
                .iter()
                .any(|m| n.starts_with(&format!("{m} Playback")))
    });
    if !has_analog {
        return vec![];
    }
    let jacks: Vec<(&str, bool, bool)> = controls
        .iter()
        .filter(|(n, iface, _)| *iface == ctl::IFACE_CARD && is_output_jack(n))
        .map(|(n, _, v)| {
            let base = n.trim_end_matches(" Jack");
            match base.strip_suffix(" Phantom") {
                Some(b) => (b, true, *v),
                None => (base, false, *v),
            }
        })
        .collect();
    if jacks.is_empty() {
        // No jack sensing (desktop line out, QEMU): one output, always there.
        return vec![AnalogOutput {
            card,
            card_id: card_id.into(),
            jack: String::new(),
            name: "Analog output".into(),
            connected: true,
        }];
    }
    // The codec mutes fixed outputs (speakers) while a jack is in use.
    let plugged = jacks.iter().any(|(_, phantom, on)| !phantom && *on);
    jacks
        .iter()
        .map(|&(jack, phantom, on)| AnalogOutput {
            card,
            card_id: card_id.into(),
            jack: jack.into(),
            name: jack_label(jack),
            connected: if phantom { !plugged } else { on },
        })
        .collect()
}

/// Analog outputs of every card that isn't USB (HD-Audio laptops, desktops).
pub fn analog_outputs(proc_asound: &Path) -> Vec<AnalogOutput> {
    let mut out = Vec::new();
    let Ok(cards) = std::fs::read_dir(proc_asound) else {
        return out;
    };
    let mut cards: Vec<(u32, PathBuf)> = cards
        .flatten()
        .filter_map(|c| {
            Some((
                c.file_name().to_str()?.strip_prefix("card")?.parse().ok()?,
                c.path(),
            ))
        })
        .collect();
    cards.sort();
    for (n, path) in cards {
        if path.join("usbid").exists() {
            continue;
        }
        let card_id = std::fs::read_to_string(path.join("id"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| format!("card{n}"));
        let Ok(c) = ctl::Ctl::open(n) else { continue };
        let Ok(elems) = c.list() else { continue };
        let controls: Vec<(String, i32, bool)> = elems
            .iter()
            .map(|e| {
                let on = e.iface == ctl::IFACE_CARD
                    && is_output_jack(&e.name)
                    && c.read(e.numid, 1)
                        .ok()
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0)
                        != 0;
                (e.name.clone(), e.iface, on)
            })
            .collect();
        out.extend(analog_from_controls(n, &card_id, &controls));
    }
    out
}

/// Unmute a card's analog playback controls and set their volumes to full
/// level: 0 dB, or the top of the range for a control with no dB scale.
/// The kernel starts HD-Audio outputs muted at 0 (there is no alsactl
/// restoring levels), and the volume the user sets is applied in software
/// on top (decision 0015), so the hardware is a fixed gain that must not
/// attenuate. Steps above 0 dB are left out: they would clip.
pub fn unmute_analog(card: u32) -> std::io::Result<Vec<String>> {
    let c = ctl::Ctl::open(card)?;
    let mut set = Vec::new();
    for e in c.list()? {
        if e.iface != ctl::IFACE_MIXER
            || !ANALOG_MIXER
                .iter()
                .any(|m| e.name.starts_with(&format!("{m} Playback")))
        {
            continue;
        }
        let info = c.info(e.numid)?;
        let value = match (
            info.kind,
            e.name.ends_with(" Switch"),
            e.name.ends_with(" Volume"),
        ) {
            (ctl::TYPE_BOOLEAN, true, _) => 1,
            (ctl::TYPE_INTEGER, _, true) => c
                .tlv(e.numid)
                .ok()
                .and_then(|tlv| ctl::zero_db_value(&tlv, info.min, info.max))
                .unwrap_or(info.max),
            _ => continue,
        };
        c.write(e.numid, &vec![value; info.count as usize])?;
        set.push(format!("{}={value}", e.name));
    }
    Ok(set)
}

/// PCM devices of `card` whose HDMI/DP jack reports a screen, from the
/// "HDMI/DP,pcm=N Jack" controls, in order.
pub fn connected_hdmi_pcms(card: u32) -> Vec<u32> {
    let Ok(c) = ctl::Ctl::open(card) else {
        return vec![];
    };
    let Ok(elems) = c.list() else { return vec![] };
    let mut out: Vec<u32> = elems
        .iter()
        .filter(|e| e.iface == ctl::IFACE_CARD)
        .filter_map(|e| {
            let n = e
                .name
                .strip_prefix("HDMI/DP,pcm=")?
                .strip_suffix(" Jack")?
                .parse()
                .ok()?;
            let on = c.read(e.numid, 1).ok()?.first().copied()? != 0;
            on.then_some(n)
        })
        .collect();
    out.sort_unstable();
    out
}

/// The codec chip `codec` of `card` ("Intel Kabylake HDMI").
/// A parsed codec file: name, output rates, sample sizes.
type CodecInfo = (Option<String>, Vec<u32>, Vec<u32>);

/// Codec files are large (every widget of the chip) and only change when
/// cards come and go, while audiod looks at every jack or ELD change: each
/// is parsed once per card set (the text of /proc/asound/cards).
static CODECS: std::sync::Mutex<Option<(String, std::collections::HashMap<PathBuf, CodecInfo>)>> =
    std::sync::Mutex::new(None);

fn codec_info(proc_asound: &Path, path: &Path) -> Option<CodecInfo> {
    let cards = std::fs::read_to_string(proc_asound.join("cards")).unwrap_or_default();
    let mut cache = CODECS.lock().unwrap();
    if cache.as_ref().is_none_or(|(c, _)| *c != cards) {
        *cache = Some((cards, Default::default()));
    }
    let map = &mut cache.as_mut()?.1;
    if let Some(i) = map.get(path) {
        return Some(i.clone());
    }
    let info = parse_hda_codec(&std::fs::read_to_string(path).ok()?);
    map.insert(path.to_path_buf(), info.clone());
    Some(info)
}

fn codec_name(proc_asound: &Path, card: u32, codec: &str) -> Option<String> {
    codec_info(
        proc_asound,
        &proc_asound.join(format!("card{card}/codec#{codec}")),
    )?
    .0
}

/// What an analog output of `card` takes: stereo, at the rates and sample
/// sizes of the card's analog codec (the first one not driving HDMI).
pub fn analog_caps(proc_asound: &Path, card: u32) -> SinkCaps {
    let mut caps = SinkCaps {
        monitor_present: true,
        pcm_max_channels: 2,
        connection: "Analog".into(),
        card: card_names(proc_asound).remove(&card).unwrap_or_default(),
        ..Default::default()
    };
    let mut codecs: Vec<PathBuf> = std::fs::read_dir(proc_asound.join(format!("card{card}")))
        .map(|d| {
            d.flatten()
                .map(|f| f.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("codec#"))
                })
                .collect()
        })
        .unwrap_or_default();
    codecs.sort();
    for path in codecs {
        let Some((name, rates, bits)) = codec_info(proc_asound, &path) else {
            continue;
        };
        if name.as_deref().is_some_and(|n| n.contains("HDMI")) {
            continue;
        }
        caps.chip = name;
        caps.pcm_rates = rates.clone();
        caps.formats = vec![FormatCaps {
            name: "LPCM".into(),
            channels: 2,
            rates,
            bits,
            max_kbps: None,
        }];
        break;
    }
    caps
}

/// Find every HDMI pin with a monitor attached.
pub fn hdmi_pins(proc_asound: &Path) -> Vec<HdmiPin> {
    let names = card_names(proc_asound);
    let mut pins = Vec::new();
    let Ok(cards) = std::fs::read_dir(proc_asound) else {
        return pins;
    };
    for card in cards.flatten() {
        let name = card.file_name().to_string_lossy().into_owned();
        let Some(n) = name.strip_prefix("card").and_then(|n| n.parse().ok()) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(card.path()) else {
            continue;
        };
        for f in files.flatten() {
            if !f.file_name().to_string_lossy().starts_with("eld#") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(f.path()) {
                let mut caps = parse_eld(&text);
                if caps.monitor_present {
                    caps.card = names.get(&n).cloned().unwrap_or_default();
                    // eld#C.P: pin P of codec C.
                    let codec = f
                        .file_name()
                        .to_string_lossy()
                        .trim_start_matches("eld#")
                        .split('.')
                        .next()
                        .unwrap_or("0")
                        .to_string();
                    caps.chip = codec_name(proc_asound, n, &codec);
                    pins.push(HdmiPin {
                        card: n,
                        eld_path: f.path(),
                        caps,
                    });
                }
            }
        }
    }
    pins
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELD: &str = "monitor_present\t\t1
eld_valid\t\t1
monitor_name\t\tAVR-X2800H
connection_type\t\tHDMI
sad_count\t\t4
sad0_coding_type\t[0x1] LPCM
sad0_channels\t\t8
sad0_rates\t\t[0x1ee0] 32000 44100 48000 88200 96000 176400 192000
sad0_bits\t\t[0xe0000] 16 20 24
sad1_coding_type\t[0x2] AC-3
sad1_channels\t\t8
sad1_rates\t\t[0xe0] 32000 44100 48000
sad2_coding_type\t[0xa] E-AC-3/DD+ (Dolby Digital Plus)
sad2_channels\t\t8
sad2_rates\t\t[0xc0] 44100 48000
sad3_coding_type\t[0xc] MLP (Dolby TrueHD)
sad3_channels\t\t8
sad3_rates\t\t[0x1480] 48000 96000 192000
";

    fn policy() -> AudioPolicy {
        AudioPolicy::load_from(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/audio-formats.toml"),
        )
        .unwrap()
    }

    #[test]
    fn parses_receiver_eld() {
        let c = parse_eld(ELD);
        assert!(c.monitor_present);
        assert_eq!(c.monitor_name, "AVR-X2800H");
        assert_eq!(c.pcm_max_channels, 8);
        assert!(c.pcm_rates.contains(&96000));
        assert_eq!(c.bitstreams, vec!["ac3", "eac3", "truehd"]);
        // Everything it lists, for diagnostics.
        assert_eq!(c.connection, "HDMI");
        let f: Vec<_> = c
            .formats
            .iter()
            .map(|f| (f.name.as_str(), f.channels, f.bits.clone()))
            .collect();
        assert_eq!(
            f,
            vec![
                ("LPCM", 8, vec![16, 20, 24]),
                ("AC-3", 8, vec![]),
                ("E-AC-3", 8, vec![]),
                ("Dolby TrueHD", 8, vec![])
            ]
        );
        assert_eq!(c.formats[3].rates, vec![48000, 96000, 192000]);
    }

    #[test]
    fn reads_an_hda_codec() {
        let text = "Codec: Realtek ALC269VC\nAddress: 0\nNode 0x02 [Audio Output] wcaps 0x41d: Stereo Amp-Out\n  PCM:\n    rates [0x560]: 44100 48000 96000 192000\n    bits [0xe]: 16 20 24\n    formats [0x1]: PCM\nNode 0x03 [Audio Output] wcaps 0x41d: Stereo Amp-Out\n  PCM:\n    rates [0x60]: 44100 48000\n";
        let (name, rates, bits) = parse_hda_codec(text);
        assert_eq!(name.as_deref(), Some("Realtek ALC269VC"));
        assert_eq!(rates, vec![44100, 48000, 96000, 192000]);
        assert_eq!(bits, vec![16, 20, 24]);
    }

    #[test]
    fn passthrough_needs_policy_sink_and_device_settings() {
        let c = parse_eld(ELD);
        let p = policy();
        let auto = AudioDevice::default();
        assert_eq!(
            decide(&p, &c, &auto, "truehd", 8, 48000),
            AudioPath::Passthrough
        );
        // Sink lacks DTS: decode.
        assert_eq!(
            decide(&p, &c, &auto, "dts", 6, 48000),
            AudioPath::Pcm {
                channels: 6,
                rate: 48000
            }
        );
        // TrueHD turned off for this device: decoded, other formats still pass.
        let no_truehd = AudioDevice {
            passthrough_off: vec!["truehd".into()],
            ..Default::default()
        };
        assert_eq!(
            decide(&p, &c, &no_truehd, "truehd", 8, 48000),
            AudioPath::Pcm {
                channels: 8,
                rate: 48000
            }
        );
        assert_eq!(enabled_passthrough(&p, &c, &no_truehd), vec!["ac3", "eac3"]);
        // Decode to PCM: multichannel, no bitstream. Stereo: two channels.
        let pcm = AudioDevice {
            surround: SurroundMode::Pcm,
            ..Default::default()
        };
        assert_eq!(
            decide(&p, &c, &pcm, "ac3", 6, 48000),
            AudioPath::Pcm {
                channels: 6,
                rate: 48000
            }
        );
        let stereo = AudioDevice {
            surround: SurroundMode::Stereo,
            ..Default::default()
        };
        assert_eq!(
            decide(&p, &c, &stereo, "ac3", 6, 48000),
            AudioPath::Pcm {
                channels: 2,
                rate: 48000
            }
        );
        // Unlisted rate resampled to 48k.
        assert_eq!(
            decide(&p, &c, &auto, "aac", 2, 32000),
            AudioPath::Pcm {
                channels: 2,
                rate: 48000
            }
        );
    }

    #[test]
    fn pcm_settings_follow_what_the_device_takes() {
        let c = parse_eld(ELD);
        let p = policy();
        // Rates it takes that the policy allows; 16 and 24 bits (no 20 or
        // 32 setting); up to 7.1.
        assert_eq!(pcm_rate_choices(&p, &c), vec![44100, 48000, 88200, 96000]);
        assert_eq!(pcm_bit_choices(&c), vec![16, 24]);
        assert_eq!(pcm_channel_choices(&p, &c), vec![2, 6, 8]);
        // A fixed rate and 5.1, whatever the content.
        let fixed = AudioDevice {
            surround: SurroundMode::Pcm,
            pcm_rate: 96000,
            pcm_bits: 24,
            pcm_channels: 6,
            ..Default::default()
        };
        assert_eq!(
            decide(&p, &c, &fixed, "flac", 8, 44100),
            AudioPath::Pcm {
                channels: 6,
                rate: 96000
            }
        );
        assert_eq!(fixed_bits(&c, &fixed), Some(24));
        // Values the device doesn't take count as Auto.
        let odd = AudioDevice {
            pcm_rate: 192000,
            pcm_bits: 32,
            pcm_channels: 4,
            ..Default::default()
        };
        assert_eq!(fixed_rate(&p, &c, &odd), None);
        assert_eq!(fixed_bits(&c, &odd), None);
        assert_eq!(max_channels(&p, &c, &odd), 8);
        // Stereo wins over the Channels setting.
        let stereo = AudioDevice {
            surround: SurroundMode::Stereo,
            pcm_channels: 8,
            ..Default::default()
        };
        assert_eq!(max_channels(&p, &c, &stereo), 2);
        // A device that says nothing about sample sizes.
        assert_eq!(pcm_bit_choices(&SinkCaps::default()), vec![16, 24]);
    }

    #[test]
    fn hdmi_sink_identity_comes_from_the_eld() {
        let text = format!("{ELD}manufacture_id\t\t0x4c2d\nproduct_id\t\t0xf71\n");
        let pin = HdmiPin {
            card: 0,
            eld_path: PathBuf::from("eld#0.0"),
            caps: parse_eld(&text),
        };
        assert_eq!(pin.device_id(), "hdmi:4c2d0f71:AVR-X2800H");
    }

    #[test]
    fn headphone_jack_and_speakers() {
        let c = |n: &str, iface, v| (n.to_string(), iface, v);
        let mut controls = vec![
            c("Master Playback Volume", ctl::IFACE_MIXER, false),
            c("Headphone Playback Switch", ctl::IFACE_MIXER, false),
            c("Speaker Playback Switch", ctl::IFACE_MIXER, false),
            c("Headphone Jack", ctl::IFACE_CARD, false),
            c("Speaker Phantom Jack", ctl::IFACE_CARD, true),
            c("Mic Jack", ctl::IFACE_CARD, true),
            c("HDMI/DP,pcm=3 Jack", ctl::IFACE_CARD, true),
        ];
        let outs = analog_from_controls(0, "PCH", &controls);
        let state: Vec<(String, String, bool)> = outs
            .iter()
            .map(|o| (o.device_id(), o.name.clone(), o.connected))
            .collect();
        assert_eq!(
            state,
            vec![
                ("analog:PCH:Headphone".into(), "Headphones".into(), false),
                ("analog:PCH:Speaker".into(), "Speakers".into(), true),
            ]
        );
        // Headset plugged in: the speakers are muted by the codec.
        controls[3].2 = true;
        let outs = analog_from_controls(0, "PCH", &controls);
        assert_eq!(
            outs.iter().map(|o| o.connected).collect::<Vec<_>>(),
            vec![true, false]
        );
    }

    #[test]
    fn analog_without_jack_sensing_and_hdmi_only_cards() {
        let c = |n: &str, iface, v| (n.to_string(), iface, v);
        let line = analog_from_controls(
            1,
            "Intel",
            &[c("Master Playback Volume", ctl::IFACE_MIXER, false)],
        );
        assert_eq!(line.len(), 1);
        assert_eq!(
            (line[0].device_id(), line[0].connected),
            ("analog:Intel:out".to_string(), true)
        );
        // An HDMI-only card has no analog output.
        let hdmi = [
            c("IEC958 Playback Switch", ctl::IFACE_MIXER, false),
            c("HDMI/DP,pcm=3 Jack", ctl::IFACE_CARD, true),
        ];
        assert!(analog_from_controls(0, "HDMI", &hdmi).is_empty());
    }

    #[test]
    fn reads_usb_audio_cards() {
        let dir = std::env::temp_dir().join(format!("matte-alsa-usb-{}", std::process::id()));
        let card = dir.join("card1");
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(dir.join("cards"), " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xfe\n 1 [Dock           ]: USB-Audio - WD15 Dock\n                      Dell-WD15-Dock\n").unwrap();
        std::fs::write(card.join("usbid"), "0bda:4014\n").unwrap();
        std::fs::write(
            card.join("stream0"),
            "Dell-WD15-Dock : USB Audio\n\nPlayback:\n  Status: Stop\n  Interface 2\n    Altset 1\n    Format: S24_3LE\n    Channels: 2\n    Rates: 44100, 48000\n\nCapture:\n  Interface 3\n    Channels: 1\n    Rates: 16000\n",
        )
        .unwrap();
        let outs = usb_outputs(&dir);
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].device_id(), "usb:0bda:4014:WD15 Dock");
        assert_eq!(outs[0].caps.pcm_max_channels, 2);
        assert_eq!(outs[0].caps.pcm_rates, vec![44100, 48000]);
        assert!(outs[0].caps.bitstreams.is_empty());
        assert_eq!(outs[0].caps.sample_formats, vec!["S24_3LE"]);
        assert_eq!(outs[0].caps.formats[0].bits, vec![24]);
        assert_eq!(
            (outs[0].caps.card.as_str(), outs[0].caps.chip.as_deref()),
            ("WD15 Dock", Some("USB 0bda:4014"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
