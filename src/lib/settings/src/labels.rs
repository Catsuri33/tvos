//! Names the UI gives audio devices and formats: Settings, its
//! Diagnostics, Quick settings and the player's information panel.

use matte_ipc::OutputKind;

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

/// A size as drives are sold, in decimal units: "734 MB", "1.5 GB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{:.0} {}", v, UNITS[u])
    } else {
        format!("{:.1} {}", v, UNITS[u]).replace(".0 ", " ")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_are_decimal() {
        assert_eq!(super::size(0), "0 bytes");
        assert_eq!(super::size(999), "999 bytes");
        assert_eq!(super::size(1_536_000), "1.5 MB");
        assert_eq!(super::size(734_003_200), "734 MB");
        assert_eq!(super::size(2_000_000_000), "2 GB");
    }
}
