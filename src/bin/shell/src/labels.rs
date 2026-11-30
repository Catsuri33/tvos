//! Names the UI gives audio devices and formats, shared by Settings and
//! Settings > Diagnostics.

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
