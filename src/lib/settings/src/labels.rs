//! Names the UI gives audio devices and formats: Settings, its
//! Diagnostics, Quick settings and the player's information panel.

use tvos_ipc::OutputKind;

/// What kind of output a device is.
pub fn output_kind(k: OutputKind) -> &'static str {
    match k {
        OutputKind::Hdmi => "HDMI",
        OutputKind::Usb => "USB",
        OutputKind::Analog => "Headphone jack / speakers",
        OutputKind::Bluetooth => "Bluetooth",
    }
}

/// A passthrough format (audio-formats.toml's names) in full.
pub fn passthrough_full(f: &str) -> &str {
    match f {
        "ac3" => "Dolby Digital (AC-3)",
        "eac3" => "Dolby Digital Plus (E-AC-3)",
        "truehd" => "Dolby TrueHD",
        "dts" => "DTS",
        "dtshd-ma" => "DTS-HD Master Audio",
        other => other,
    }
}

/// A passthrough format, short.
pub fn passthrough_short(f: &str) -> &str {
    match f {
        "ac3" => "AC-3",
        "eac3" => "E-AC-3",
        "truehd" => "TrueHD",
        "dts" => "DTS",
        "dtshd-ma" => "DTS-HD MA",
        other => other,
    }
}

/// A sample rate: "48 kHz", "44.1 kHz".
pub fn rate(r: u32) -> String {
    if r.is_multiple_of(1000) {
        format!("{} kHz", r / 1000)
    } else {
        format!("{:.1} kHz", r as f64 / 1000.0)
    }
}

/// A PCM channel count as a speaker layout: "Stereo", "5.1", "7.1".
pub fn channels(c: u32) -> String {
    match c {
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        c => format!("{c} channels"),
    }
}
