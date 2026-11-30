//! tvos-audiod: audio outputs.
//!
//! Finds HDMI sinks through their ELD, USB audio devices (headsets, DACs)
//! and analog outputs (the headphone jack, built-in speakers, line out:
//! unmuted when their card appears, see `analog_volume_percent`), applies each device's own settings (`audio_devices` in the
//! settings file: surround mode, formats passed through, lip-sync delay),
//! and picks the output sound goes to: the one chosen in Settings if it's
//! connected, else the one plugged in last. The player asks audiod for
//! this before choosing between passthrough and PCM.
//!
//! Bluetooth headphones and speakers are outputs too, from bluez-alsa (see
//! `bluetooth`).
//!
//! Not in this build: UI sound mixing. UI sound requests are refused, not
//! silently dropped.

mod bluetooth;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tvos_alsa::{analog_outputs, enabled_passthrough, hdmi_pins, max_channels, passthrough_formats, unmute_analog, usb_outputs, SinkCaps};
use tvos_ipc::*;
use tvos_policy::AudioPolicy;
use tvos_settings::Settings;

/// Order in which outputs appeared: higher = plugged in later.
#[derive(Default)]
struct Arrivals {
    seq: HashMap<String, u64>,
    next: u64,
}

impl Arrivals {
    /// Note the outputs present now (in the order given) and forget the
    /// ones that went away.
    fn update(&mut self, ids: &[String]) {
        self.seq.retain(|id, _| ids.contains(id));
        for id in ids {
            if !self.seq.contains_key(id) {
                self.next += 1;
                self.seq.insert(id.clone(), self.next);
            }
        }
    }

    fn latest(&self) -> Option<&String> {
        self.seq.iter().max_by_key(|(_, s)| **s).map(|(id, _)| id)
    }
}

fn output(
    policy: &AudioPolicy,
    settings: &Settings,
    id: String,
    name: String,
    kind: OutputKind,
    caps: &SinkCaps,
    pcm: Option<String>,
) -> AudioOutput {
    let dev = settings.audio_device(&id);
    AudioOutput {
        supported_passthrough: passthrough_formats(policy, caps),
        passthrough: enabled_passthrough(policy, caps, &dev),
        max_pcm_channels: max_channels(policy, caps, &dev),
        device_max_channels: caps.pcm_max_channels.max(2),
        delay_ms: dev.delay_ms,
        id,
        name,
        kind,
        connected: true,
        pcm,
        details: AudioDetails {
            connection: caps.connection.clone(),
            card: caps.card.clone(),
            chip: caps.chip.clone(),
            formats: caps
                .formats
                .iter()
                .map(|f| AudioFormatCaps {
                    name: f.name.clone(),
                    channels: f.channels,
                    rates: f.rates.clone(),
                    bits: f.bits.clone(),
                    max_kbps: f.max_kbps,
                })
                .collect(),
            speakers: caps.speakers.clone(),
            latency_ms: caps.latency_ms,
            sample_formats: caps.sample_formats.clone(),
        },
    }
}

/// Cards whose analog outputs have been unmuted.
type Unmuted = std::collections::HashSet<String>;

fn scan(
    policy: &AudioPolicy,
    settings: &Settings,
    arrivals: &mut Arrivals,
    unmuted: &mut Unmuted,
    proc_asound: &Path,
    bus: Option<&zbus::blocking::Connection>,
) -> AudioStatus {
    let mut outputs: Vec<AudioOutput> = Vec::new();
    // Order of appearance decides Auto at boot (the last one wins): built-in
    // speakers and line outs, then HDMI, then headphones in the jack and USB
    // devices. So a TV beats the laptop's speakers, and a headset that is
    // already plugged in beats the TV.
    let analog = analog_outputs(proc_asound);
    for a in &analog {
        if unmuted.insert(a.card_id.clone()) {
            match unmute_analog(a.card, policy.analog_volume_percent) {
                Ok(set) => log::info!("card {} ({}): analog playback at {}%: {set:?}", a.card, a.card_id, policy.analog_volume_percent),
                Err(e) => log::warn!("card {} ({}): can't unmute analog playback: {e}", a.card, a.card_id),
            }
        }
    }
    unmuted.retain(|id| analog.iter().any(|a| &a.card_id == id));
    let analog_caps: HashMap<u32, SinkCaps> = analog.iter().map(|a| (a.card, tvos_alsa::analog_caps(proc_asound, a.card))).collect();
    for a in analog.iter().filter(|a| a.connected && a.jack != "Headphone" && !a.jack.starts_with("Headphone")) {
        outputs.push(output(policy, settings, a.device_id(), a.name.clone(), OutputKind::Analog, &analog_caps[&a.card], Some(format!("hw:{},0", a.card))));
    }
    // Each card's connected HDMI pins (in ELD order) play through its
    // connected HDMI PCM devices (in number order).
    let mut hdmi_used: HashMap<u32, usize> = HashMap::new();
    for pin in hdmi_pins(proc_asound) {
        let name = if pin.caps.monitor_name.is_empty() { "HDMI".into() } else { pin.caps.monitor_name.clone() };
        let k = hdmi_used.entry(pin.card).or_default();
        let pcm = tvos_alsa::connected_hdmi_pcms(pin.card).get(*k).map(|d| format!("hw:{},{d}", pin.card));
        *k += 1;
        outputs.push(output(policy, settings, pin.device_id(), name, OutputKind::Hdmi, &pin.caps, pcm));
    }
    for a in analog.iter().filter(|a| a.connected && (a.jack == "Headphone" || a.jack.starts_with("Headphone"))) {
        outputs.push(output(policy, settings, a.device_id(), a.name.clone(), OutputKind::Analog, &analog_caps[&a.card], Some(format!("hw:{},0", a.card))));
    }
    for usb in usb_outputs(proc_asound) {
        outputs.push(output(policy, settings, usb.device_id(), usb.name.clone(), OutputKind::Usb, &usb.caps, Some(format!("hw:{},0", usb.card))));
    }
    // Bluetooth headphones and speakers, in the order they connected.
    for bt in bus.map(bluetooth::outputs).unwrap_or_default() {
        outputs.push(output(policy, settings, bt.device_id(), bt.name.clone(), OutputKind::Bluetooth, &bt.caps, Some(bt.pcm.clone())));
    }
    // Two identical devices: the second gets a suffix so each has its own id.
    let mut seen: HashMap<String, u32> = HashMap::new();
    for o in &mut outputs {
        let n = seen.entry(o.id.clone()).or_default();
        *n += 1;
        if *n > 1 {
            o.id = format!("{}#{n}", o.id);
        }
    }
    let ids: Vec<String> = outputs.iter().map(|o| o.id.clone()).collect();
    arrivals.update(&ids);
    let active = settings
        .audio_output
        .as_ref()
        .filter(|p| ids.contains(p))
        .or_else(|| arrivals.latest())
        .cloned();
    let volume_method = active.as_ref().and_then(|a| outputs.iter().find(|o| &o.id == a)).map(|o| match o.kind {
        OutputKind::Hdmi => VolumeMethod::Cec,
        _ => VolumeMethod::Software,
    });
    AudioStatus { outputs, active, volume_method }
}

fn main() {
    tvos_ipc::logger::init("audiod");
    let policy = match AudioPolicy::load() {
        Ok(p) => p,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let status = Arc::new(Mutex::new(AudioStatus::default()));
    {
        let status = status.clone();
        std::thread::spawn(move || {
            let mut last: Option<AudioStatus> = None;
            let mut arrivals = Arrivals::default();
            let mut unmuted = Unmuted::new();
            loop {
                // The system bus, for Bluetooth outputs (none without it).
                // Opened every scan: a connection kept from before a D-Bus
                // restart would see nothing.
                let bus = zbus::blocking::Connection::system().ok();
                // The shell writes the settings; read them fresh every scan.
                let settings = tvos_settings::Store::open().get().clone();
                let s = scan(&policy, &settings, &mut arrivals, &mut unmuted, Path::new("/proc/asound"), bus.as_ref());
                if last.as_ref() != Some(&s) {
                    for o in &s.outputs {
                        log::info!(
                            "output {} ({:?}, {}, {}){}: passthrough {:?} of {:?}, up to {} channels, delay {} ms",
                            o.id,
                            o.kind,
                            o.name,
                            o.pcm.as_deref().unwrap_or("no PCM"),
                            if s.active.as_ref() == Some(&o.id) { " [active]" } else { "" },
                            o.passthrough,
                            o.supported_passthrough,
                            o.max_pcm_channels,
                            o.delay_ms
                        );
                    }
                    if s.outputs.is_empty() {
                        log::info!("no audio output connected");
                    }
                    last = Some(s.clone());
                }
                *status.lock().unwrap() = s;
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    }
    let server = match Server::bind("audiod") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    server.serve(move |mut c| {
        while let Ok(Some(req)) = c.recv::<AudioRequest>() {
            let resp = match req {
                AudioRequest::Status => AudioResponse::Status(status.lock().unwrap().clone()),
                AudioRequest::PlaySound { .. } => {
                    AudioResponse::Error { message: "UI sounds aren't implemented in this build".into() }
                }
            };
            if c.send(&resp).is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_device_plugged_in_last() {
        let mut a = Arrivals::default();
        a.update(&["hdmi:tv".into(), "usb:headset".into()]);
        assert_eq!(a.latest().map(String::as_str), Some("usb:headset"));
        a.update(&["hdmi:tv".into()]);
        assert_eq!(a.latest().map(String::as_str), Some("hdmi:tv"));
        a.update(&["hdmi:tv".into(), "usb:headset".into()]);
        assert_eq!(a.latest().map(String::as_str), Some("usb:headset"));
    }
}
