//! EDID parsing for a TV: who made it and what it is, which signals it
//! takes (bit depths, colour formats and gamuts, HDR transfer functions and
//! metadata, HDMI and HDMI 2.1 capabilities), its variable refresh rate
//! range (HDMI 2.1 VRR or AMD FreeSync) and the sound it can play (CTA-861
//! short audio descriptors). Checked against edid-decode.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Edid {
    pub manufacturer: String,
    pub product_code: u16,
    pub name: Option<String>,
    pub hdr: HdrSupport,
    /// Variable refresh rate range the TV declares, if any.
    pub vrr: Option<VrrRange>,
    /// Vertical rate limits from the base block (0xFD descriptor). Not a
    /// VRR claim on its own: many fixed-rate TVs report a range.
    pub range_limits: Option<(f64, f64)>,
    /// EDID version and revision, e.g. (1, 3).
    pub version: (u8, u8),
    /// Serial number: the 0xFF descriptor's text, else the base block's
    /// number when it isn't 0.
    pub serial: Option<String>,
    /// Year of manufacture (or model year), and week if given.
    pub year: Option<u16>,
    pub week: Option<u8>,
    pub model_year: bool,
    /// Screen size, width × height in cm.
    pub size_cm: Option<(u8, u8)>,
    pub digital: bool,
    /// Bits per colour the panel takes (EDID 1.4 only).
    pub bits_per_color: Option<u8>,
    /// The input, as EDID 1.4 names it ("HDMI", "DisplayPort", ...).
    pub interface: Option<&'static str>,
    /// The CTA-861 extension, present on every TV.
    pub cta: Option<Cta>,
    /// The bytes as read, for another process to parse (Settings).
    pub raw: Vec<u8>,
}

impl Edid {
    /// The TV tunes its picture for games when a source says it sends one
    /// (HDMI content type Game, CNC3): its game mode, with less lag.
    pub fn game_content_type(&self) -> bool {
        self.cta
            .as_ref()
            .and_then(|c| c.hdmi.as_ref())
            .is_some_and(|h| h.content_types.contains(&"Game"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VrrSource {
    /// HDMI Forum vendor-specific block (HDMI 2.1 VRR).
    HdmiForum,
    /// AMD vendor-specific block (FreeSync over HDMI).
    FreeSync,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VrrRange {
    pub min_hz: f64,
    /// `None`: up to the refresh rate of the current mode (HDMI VRRmax = 0).
    pub max_hz: Option<f64>,
    pub source: VrrSource,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HdrSupport {
    /// Traditional gamma, SDR range (declared in the HDR block).
    pub sdr: bool,
    pub pq: bool,  // SMPTE ST 2084 (HDR10)
    pub hlg: bool, // ARIB STD-B67
    /// Desired content max luminance in cd/m², if the TV reports it.
    pub max_luminance: Option<f32>,
    /// Desired content max frame-average luminance, cd/m².
    pub max_frame_avg: Option<f32>,
    /// Desired content min luminance, cd/m².
    pub min_luminance: Option<f32>,
    /// HDR10+ vendor-specific video block.
    pub hdr10_plus: bool,
    /// Dolby Vision vendor-specific video block.
    pub dolby_vision: bool,
}

/// What the CTA-861 extension declares.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cta {
    pub revision: u8,
    pub underscan: bool,
    pub basic_audio: bool,
    pub ycbcr444: bool,
    pub ycbcr422: bool,
    /// Some modes in YCbCr 4:2:0 (4:2:0 video or capability map block).
    pub ycbcr420: bool,
    pub hdmi: Option<HdmiVsdb>,
    pub hdmi_forum: Option<HdmiForum>,
    /// Colorimetry data block: "BT.2020 RGB", "DCI-P3", ...
    pub colorimetry: Vec<&'static str>,
    /// Short audio descriptors: what the TV (or what is behind it) plays.
    pub audio: Vec<ShortAudio>,
    /// Speaker allocation: "FL/FR", "LFE", ...
    pub speakers: Vec<&'static str>,
}

/// HDMI 1.4 vendor-specific data block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HdmiVsdb {
    /// CEC physical address, e.g. [1, 0, 0, 0].
    pub physical_address: [u8; 4],
    /// Deep colour: bits per pixel beyond 24 (30, 36, 48).
    pub deep_color: Vec<u8>,
    /// Deep colour in YCbCr 4:4:4 too.
    pub deep_color_444: bool,
    pub max_tmds_mhz: Option<u32>,
    /// The content types the TV tunes its picture for when a source names
    /// one (CNC bits): "Graphics", "Photo", "Cinema", "Game".
    pub content_types: Vec<&'static str>,
}

/// HDMI Forum vendor-specific data block (HDMI 2.x).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HdmiForum {
    pub version: u8,
    pub max_tmds_mhz: Option<u32>,
    pub scdc: bool,
    /// Fixed Rate Link: lanes and Gbit/s per lane (HDMI 2.1).
    pub max_frl: Option<(u8, u8)>,
    /// Deep colour in YCbCr 4:2:0: bits per pixel (30, 36, 48).
    pub deep_color_420: Vec<u8>,
    /// Auto low-latency mode (the TV's game mode on request).
    pub allm: bool,
}

/// One CTA-861 short audio descriptor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortAudio {
    pub format: &'static str,
    pub channels: u8,
    pub rates: Vec<u32>,
    /// LPCM sample sizes.
    pub bits: Vec<u8>,
    /// Max bit rate in kbit/s (AC-3, DTS and other older formats).
    pub max_kbps: Option<u32>,
    /// E-AC-3 with Joint Object Coding (Dolby Atmos).
    pub atmos: bool,
}

#[derive(Debug, PartialEq)]
pub enum EdidError {
    TooShort,
    BadHeader,
    BadChecksum(usize),
}

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

fn descriptor_text(d: &[u8]) -> String {
    d[5..18]
        .iter()
        .take_while(|&&b| b != 0x0a)
        .map(|&b| b as char)
        .collect::<String>()
        .trim_end()
        .to_string()
}

pub fn parse(data: &[u8]) -> Result<Edid, EdidError> {
    if data.len() < 128 {
        return Err(EdidError::TooShort);
    }
    if data[..8] != HEADER {
        return Err(EdidError::BadHeader);
    }
    for (i, block) in data.chunks_exact(128).enumerate() {
        if block.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
            return Err(EdidError::BadChecksum(i));
        }
    }

    // Manufacturer: three 5-bit letters, big endian.
    let m = u16::from_be_bytes([data[8], data[9]]);
    let letter = |shift: u16| (((m >> shift) & 0x1f) as u8 + b'A' - 1) as char;
    let manufacturer: String = [letter(10), letter(5), letter(0)].iter().collect();
    let product_code = u16::from_le_bytes([data[10], data[11]]);
    let serial_number = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
    let version = (data[18], data[19]);
    let (week, year_byte) = (data[16], data[17]);
    let model_year = week == 0xff;
    let year = (year_byte != 0).then_some(1990 + year_byte as u16);
    let week = (week != 0 && week != 0xff).then_some(week);
    let digital = data[20] & 0x80 != 0;
    let edid14 = version >= (1, 4);
    let bits_per_color = (digital && edid14)
        .then(|| match (data[20] >> 4) & 7 {
            1 => Some(6),
            2 => Some(8),
            3 => Some(10),
            4 => Some(12),
            5 => Some(14),
            6 => Some(16),
            _ => None,
        })
        .flatten();
    let interface = (digital && edid14)
        .then(|| match data[20] & 0x0f {
            1 => Some("DVI"),
            2 | 3 => Some("HDMI"),
            4 => Some("MDDI"),
            5 => Some("DisplayPort"),
            _ => None,
        })
        .flatten();
    let size_cm = (data[21] != 0 && data[22] != 0).then_some((data[21], data[22]));

    // Display descriptors at 54, 72, 90, 108: 0xFC product name, 0xFF
    // serial, 0xFD range limits.
    let mut name = None;
    let mut serial = None;
    let mut range_limits = None;
    for off in [54, 72, 90, 108] {
        let d = &data[off..off + 18];
        if d[0] != 0 || d[1] != 0 {
            continue;
        }
        match d[3] {
            0xfc => name = Some(descriptor_text(d)),
            0xff => serial = Some(descriptor_text(d)).filter(|s| !s.is_empty()),
            0xfd => {
                // EDID 1.4 rate offsets: bit 1 adds 255 to the max, bits 1+0 to both.
                let max_off = if d[4] & 0x02 != 0 { 255.0 } else { 0.0 };
                let min_off = if d[4] & 0x03 == 0x03 { 255.0 } else { 0.0 };
                range_limits = Some((d[5] as f64 + min_off, d[6] as f64 + max_off));
            }
            _ => {}
        }
    }
    let serial = serial.or_else(|| (serial_number != 0).then(|| serial_number.to_string()));

    let mut hdr = HdrSupport::default();
    let mut vrr = None;
    let mut cta = None;
    let extensions = data[126] as usize;
    for i in 1..=extensions {
        let Some(block) = data.get(i * 128..(i + 1) * 128) else {
            break;
        };
        if block[0] == 0x02 && cta.is_none() {
            cta = Some(parse_cta(block, &mut hdr, &mut vrr));
        }
    }

    Ok(Edid {
        raw: data.to_vec(),
        manufacturer,
        product_code,
        name,
        hdr,
        vrr,
        range_limits,
        version,
        serial,
        year,
        week,
        model_year,
        size_cm,
        digital,
        bits_per_color,
        interface,
        cta,
    })
}

/// HDMI Forum VSDB payload (after the OUI): byte 8 holds VRRmin (bits 5..0)
/// and VRRmax bits 9..8 (bits 7..6), byte 9 VRRmax bits 7..0. Checked
/// against edid-decode.
fn hdmi_forum_vrr(p: &[u8]) -> Option<VrrRange> {
    let (b8, b9) = (*p.get(8)?, *p.get(9)?);
    let min = (b8 & 0x3f) as f64;
    let max = (((b8 as u16 & 0xc0) << 2) | b9 as u16) as f64;
    (min > 0.0).then_some(VrrRange {
        min_hz: min,
        max_hz: (max > 0.0).then_some(max),
        source: VrrSource::HdmiForum,
    })
}

/// AMD VSDB payload: bytes 5 and 6 are the FreeSync minimum and maximum.
fn freesync_vrr(p: &[u8]) -> Option<VrrRange> {
    let (min, max) = (*p.get(5)? as f64, *p.get(6)? as f64);
    (min > 0.0 && max > min).then_some(VrrRange {
        min_hz: min,
        max_hz: Some(max),
        source: VrrSource::FreeSync,
    })
}

/// Deep colour flags (bits 4, 5, 6 = 30, 36, 48 bits per pixel).
fn deep_colors(flags: u8, first_bit: u8) -> Vec<u8> {
    [30, 36, 48]
        .into_iter()
        .enumerate()
        .filter(|(i, _)| flags & (1 << (first_bit + *i as u8)) != 0)
        .map(|(_, b)| b)
        .collect()
}

/// The CNC bits of the HDMI 1.4 VSDB, from bit 0.
const CONTENT_TYPES: [&str; 4] = ["Graphics", "Photo", "Cinema", "Game"];

/// HDMI 1.4 VSDB payload, OUI included: physical address at 3..5, deep
/// colour flags at 5, max TMDS clock (× 5 MHz) at 6, content types (CNC)
/// at 7 bits 3..0.
fn hdmi_vsdb(p: &[u8]) -> HdmiVsdb {
    let (ab, cd) = (
        p.get(3).copied().unwrap_or(0),
        p.get(4).copied().unwrap_or(0),
    );
    let flags = p.get(5).copied().unwrap_or(0);
    HdmiVsdb {
        physical_address: [ab >> 4, ab & 0x0f, cd >> 4, cd & 0x0f],
        deep_color: deep_colors(flags, 4),
        deep_color_444: flags & 0x08 != 0,
        max_tmds_mhz: p.get(6).filter(|&&v| v != 0).map(|&v| v as u32 * 5),
        content_types: CONTENT_TYPES
            .into_iter()
            .enumerate()
            .filter(|(i, _)| p.get(7).is_some_and(|v| v & (1 << i) != 0))
            .map(|(_, t)| t)
            .collect(),
    }
}

/// HDMI Forum VSDB payload, OUI included: version at 3, max TMDS character
/// rate (× 5 MHz) at 4, SCDC at 5 bit 7, max FRL rate at 6 bits 7..4 and
/// 4:2:0 deep colour at 6 bits 2..0, ALLM at 7 bit 1.
fn hdmi_forum(p: &[u8]) -> HdmiForum {
    let b6 = p.get(6).copied().unwrap_or(0);
    HdmiForum {
        version: p.get(3).copied().unwrap_or(0),
        max_tmds_mhz: p.get(4).filter(|&&v| v != 0).map(|&v| v as u32 * 5),
        scdc: p.get(5).is_some_and(|v| v & 0x80 != 0),
        max_frl: match b6 >> 4 {
            1 => Some((3, 3)),
            2 => Some((3, 6)),
            3 => Some((4, 6)),
            4 => Some((4, 8)),
            5 => Some((4, 10)),
            6 => Some((4, 12)),
            _ => None,
        },
        deep_color_420: deep_colors(b6, 0),
        allm: p.get(7).is_some_and(|v| v & 0x02 != 0),
    }
}

const SAD_RATES: [u32; 7] = [32000, 44100, 48000, 88200, 96000, 176400, 192000];

/// CTA-861 short audio descriptors (3 bytes each).
fn short_audio(payload: &[u8]) -> Vec<ShortAudio> {
    payload
        .chunks_exact(3)
        .filter_map(|d| {
            let code = (d[0] >> 3) & 0x0f;
            let format = match code {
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
                15 => match d[2] >> 3 {
                    4 => "HE-AAC",
                    5 => "HE-AAC v2",
                    6 => "AAC LC",
                    7 => "DRA",
                    8 => "HE-AAC + MPEG Surround",
                    10 => "AAC LC + MPEG Surround",
                    11 => "MPEG-H 3D Audio",
                    12 => "AC-4",
                    13 => "LPCM 3D",
                    _ => return None,
                },
                _ => return None,
            };
            let rates = SAD_RATES
                .iter()
                .enumerate()
                .filter(|(i, _)| d[1] & (1 << i) != 0)
                .map(|(_, r)| *r)
                .collect();
            Some(ShortAudio {
                format,
                channels: (d[0] & 0x07) + 1,
                rates,
                bits: if code == 1 {
                    [16, 20, 24]
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| d[2] & (1 << i) != 0)
                        .map(|(_, b)| b)
                        .collect()
                } else {
                    vec![]
                },
                max_kbps: (2..=8)
                    .contains(&code)
                    .then_some(d[2] as u32 * 8)
                    .filter(|&k| k > 0),
                atmos: code == 10 && d[2] & 0x01 != 0,
            })
        })
        .collect()
}

fn speakers(p: &[u8]) -> Vec<&'static str> {
    const B0: [&str; 8] = [
        "FL/FR", "LFE", "FC", "BL/BR", "BC", "FLC/FRC", "RLC/RRC", "FLW/FRW",
    ];
    const B1: [&str; 8] = [
        "TpFL/TpFR",
        "TpC",
        "TpFC",
        "LS/RS",
        "LFE2",
        "TpBC",
        "SiL/SiR",
        "TpSiL/TpSiR",
    ];
    let bits = |byte: Option<&u8>, names: [&'static str; 8]| {
        let b = byte.copied().unwrap_or(0);
        names
            .into_iter()
            .enumerate()
            .filter(move |(i, _)| b & (1 << i) != 0)
            .map(|(_, n)| n)
    };
    bits(p.first(), B0).chain(bits(p.get(1), B1)).collect()
}

fn parse_cta(block: &[u8], hdr: &mut HdrSupport, vrr: &mut Option<VrrRange>) -> Cta {
    let flags = block[3];
    let mut cta = Cta {
        revision: block[1],
        underscan: flags & 0x80 != 0,
        basic_audio: flags & 0x40 != 0,
        ycbcr444: flags & 0x20 != 0,
        ycbcr422: flags & 0x10 != 0,
        ..Default::default()
    };
    let dtd_start = (block[2] as usize).min(127);
    let mut i = 4;
    while i < dtd_start {
        let tag = block[i] >> 5;
        let len = (block[i] & 0x1f) as usize;
        let payload = &block[(i + 1).min(dtd_start)..(i + 1 + len).min(dtd_start)];
        match tag {
            1 => cta.audio.extend(short_audio(payload)),
            4 => cta.speakers = speakers(payload),
            // Vendor-specific data blocks: HDMI 2.1 VRR wins over FreeSync.
            3 if payload.len() >= 3 => match payload[..3] {
                [0x03, 0x0c, 0x00] => cta.hdmi = Some(hdmi_vsdb(payload)),
                [0xd8, 0x5d, 0xc4] => {
                    cta.hdmi_forum = Some(hdmi_forum(payload));
                    if let Some(r) = hdmi_forum_vrr(payload) {
                        *vrr = Some(r);
                    }
                }
                [0x1a, 0x00, 0x00] if vrr.is_none() => *vrr = freesync_vrr(payload),
                _ => {}
            },
            7 if !payload.is_empty() => match payload[0] {
                // Vendor-specific video: HDR10+ (OUI 90-84-8B), Dolby Vision (00-D0-46).
                0x01 if payload.len() >= 4 => match payload[1..4] {
                    [0x8b, 0x84, 0x90] => hdr.hdr10_plus = true,
                    [0x46, 0xd0, 0x00] => hdr.dolby_vision = true,
                    _ => {}
                },
                0x05 if payload.len() >= 2 => {
                    const C1: [&str; 8] = [
                        "xvYCC 601",
                        "xvYCC 709",
                        "sYCC 601",
                        "opYCC 601",
                        "opRGB",
                        "BT.2020 cYCC",
                        "BT.2020 YCC",
                        "BT.2020 RGB",
                    ];
                    cta.colorimetry = C1
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| payload[1] & (1 << i) != 0)
                        .map(|(_, n)| n)
                        .collect();
                    if payload.get(2).is_some_and(|b| b & 0x80 != 0) {
                        cta.colorimetry.push("DCI-P3");
                    }
                    if payload.get(2).is_some_and(|b| b & 0x40 != 0) {
                        cta.colorimetry.push("ICtCp");
                    }
                }
                // HDR static metadata.
                0x06 if payload.len() >= 3 => {
                    let eotf = payload[1];
                    hdr.sdr = eotf & 0x01 != 0;
                    hdr.pq = eotf & 0x04 != 0;
                    hdr.hlg = eotf & 0x08 != 0;
                    let lum = |cv: u8| 50.0 * 2f32.powf(cv as f32 / 32.0);
                    hdr.max_luminance = payload.get(3).filter(|&&cv| cv != 0).map(|&cv| lum(cv));
                    hdr.max_frame_avg = payload.get(4).filter(|&&cv| cv != 0).map(|&cv| lum(cv));
                    hdr.min_luminance = match (hdr.max_luminance, payload.get(5)) {
                        (Some(max), Some(&cv)) if cv != 0 => {
                            Some(max * (cv as f32 / 255.0).powi(2) / 100.0)
                        }
                        _ => None,
                    };
                }
                // YCbCr 4:2:0 video data block / capability map.
                0x0e | 0x0f => cta.ycbcr420 = true,
                _ => {}
            },
            _ => {}
        }
        i += 1 + len;
    }
    cta
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a synthetic EDID: base block with a name, plus a CTA block with
    /// an HDR static metadata block advertising PQ and HLG.
    fn sample() -> Vec<u8> {
        let mut base = vec![0u8; 128];
        base[..8].copy_from_slice(&HEADER);
        // "SAM" = S(19) A(1) M(13)
        let m: u16 = (19 << 10) | (1 << 5) | 13;
        base[8..10].copy_from_slice(&m.to_be_bytes());
        base[10..12].copy_from_slice(&0x1234u16.to_le_bytes());
        let d = &mut base[72..90];
        d[3] = 0xfc;
        d[5..18].copy_from_slice(b"Living TV\n   ");
        base[126] = 1;
        let sum = base[..127].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        base[127] = 0u8.wrapping_sub(sum);

        let mut cta = vec![0u8; 128];
        cta[0] = 0x02;
        cta[1] = 0x03;
        // data block: extended tag (7), length 5: [0x06, eotf, sm, maxlum, maxfall]
        let blk = [0xe5, 0x06, 0x0d, 0x01, 0x80, 0x60];
        cta[4..4 + blk.len()].copy_from_slice(&blk);
        cta[2] = (4 + blk.len()) as u8;
        let sum = cta[..127].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        cta[127] = 0u8.wrapping_sub(sum);
        base.extend(cta);
        base
    }

    #[test]
    fn parses_name_manufacturer_and_hdr() {
        let e = parse(&sample()).unwrap();
        assert_eq!(e.manufacturer, "SAM");
        assert_eq!(e.product_code, 0x1234);
        assert_eq!(e.name.as_deref(), Some("Living TV"));
        assert!(e.hdr.pq && e.hdr.hlg);
        let lum = e.hdr.max_luminance.unwrap();
        assert!((lum - 800.0).abs() < 1.0, "{lum}");
    }

    #[test]
    fn parses_the_qemu_boards_simulated_tv() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../external/board/qemu/firmware/edid/matte-tv.bin"
        );
        let e = parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(e.manufacturer, "TVS");
        assert_eq!(e.name.as_deref(), Some("Matte Test TV"));
        assert!(e.hdr.pq && e.hdr.hlg);
        assert_eq!(
            e.vrr,
            Some(VrrRange {
                min_hz: 48.0,
                max_hz: None,
                source: VrrSource::HdmiForum
            })
        );
        assert_eq!(e.range_limits, Some((23.0, 121.0)));
        // Same as edid-decode reports for this file.
        assert_eq!(
            (e.version, e.year, e.week, e.size_cm),
            ((1, 3), Some(2026), Some(1), Some((110, 62)))
        );
        assert!(e.hdr.sdr && e.hdr.hdr10_plus && !e.hdr.dolby_vision);
        assert!((e.hdr.max_frame_avg.unwrap() - 351.25).abs() < 0.1);
        assert!(e.game_content_type());
        let cta = e.cta.unwrap();
        assert!(cta.underscan && cta.basic_audio && cta.ycbcr444 && cta.ycbcr422 && !cta.ycbcr420);
        assert_eq!(
            cta.colorimetry,
            vec!["BT.2020 YCC", "BT.2020 RGB", "DCI-P3"]
        );
        let hdmi = cta.hdmi.unwrap();
        assert_eq!(
            (
                hdmi.physical_address,
                hdmi.deep_color,
                hdmi.deep_color_444,
                hdmi.max_tmds_mhz
            ),
            ([1, 0, 0, 0], vec![30, 36], true, Some(340))
        );
        assert_eq!(hdmi.content_types, vec!["Graphics", "Game"]);
        let hf = cta.hdmi_forum.unwrap();
        assert_eq!(
            (hf.max_tmds_mhz, hf.scdc, hf.allm, hf.max_frl),
            (Some(600), true, true, None)
        );
        let fmt: Vec<_> = cta
            .audio
            .iter()
            .map(|a| (a.format, a.channels, a.max_kbps, a.atmos))
            .collect();
        assert_eq!(
            fmt,
            vec![
                ("LPCM", 2, None, false),
                ("AC-3", 6, Some(640), false),
                ("E-AC-3", 8, None, true)
            ]
        );
        assert_eq!(cta.audio[0].bits, vec![16, 20, 24]);
        assert_eq!(cta.audio[0].rates, vec![32000, 44100, 48000]);
        assert_eq!(cta.speakers, vec!["FL/FR", "LFE", "FC"]);
    }

    /// A CTA block holding one data block, after a sample base block.
    fn with_cta_block(blk: &[u8]) -> Vec<u8> {
        let mut e = sample();
        e.truncate(128);
        e[126] = 1;
        e[127] = 0;
        let s = e[..127].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        e[127] = 0u8.wrapping_sub(s);
        let mut cta = vec![0u8; 128];
        cta[..4].copy_from_slice(&[0x02, 0x03, 4 + blk.len() as u8, 0]);
        cta[4..4 + blk.len()].copy_from_slice(blk);
        let s = cta[..127].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        cta[127] = 0u8.wrapping_sub(s);
        e.extend(cta);
        e
    }

    #[test]
    fn parses_hdmi_forum_vrr() {
        // Same bytes edid-decode reports as "VRRmin: 48 Hz, VRRmax: 120 Hz".
        let hf = [0x6a, 0xd8, 0x5d, 0xc4, 1, 0x78, 0x80, 0, 0, 48, 120];
        let e = parse(&with_cta_block(&hf)).unwrap();
        assert_eq!(
            e.vrr,
            Some(VrrRange {
                min_hz: 48.0,
                max_hz: Some(120.0),
                source: VrrSource::HdmiForum
            })
        );
    }

    #[test]
    fn parses_freesync_range() {
        // edid-decode: "Minimum Refresh Rate: 48 Hz, Maximum Refresh Rate: 60 Hz".
        let amd = [0x68, 0x1a, 0x00, 0x00, 0x01, 0x01, 48, 60, 0x00];
        let e = parse(&with_cta_block(&amd)).unwrap();
        assert_eq!(
            e.vrr,
            Some(VrrRange {
                min_hz: 48.0,
                max_hz: Some(60.0),
                source: VrrSource::FreeSync
            })
        );
    }

    #[test]
    fn parses_the_content_types_a_tv_tunes_its_picture_for() {
        // HDMI 1.4 VSDB, physical address 1.0.0.0, no deep colour, max TMDS
        // 165 MHz, CNC: Photo and Game.
        let vsdb = [0x68, 0x03, 0x0c, 0x00, 0x10, 0x00, 0x00, 33, 0x0a];
        let e = parse(&with_cta_block(&vsdb)).unwrap();
        let hdmi = e.cta.as_ref().unwrap().hdmi.as_ref().unwrap();
        assert_eq!(hdmi.content_types, vec!["Photo", "Game"]);
        assert!(e.game_content_type());

        // Without the byte (a short block), or with no CNC bit: none.
        let short = [0x67, 0x03, 0x0c, 0x00, 0x10, 0x00, 0x00, 33];
        let latency_only = [0x68, 0x03, 0x0c, 0x00, 0x10, 0x00, 0x00, 33, 0x80];
        for vsdb in [&short[..], &latency_only[..]] {
            let e = parse(&with_cta_block(vsdb)).unwrap();
            let hdmi = e.cta.as_ref().unwrap().hdmi.as_ref().unwrap();
            assert!(hdmi.content_types.is_empty());
            assert!(!e.game_content_type());
        }
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut s = sample();
        s[20] ^= 0xff;
        assert_eq!(parse(&s), Err(EdidError::BadChecksum(0)));
    }
}
