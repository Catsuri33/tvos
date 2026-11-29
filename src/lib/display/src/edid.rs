//! Just enough EDID parsing for a TV: who made it, what it is called, which
//! HDR transfer functions it accepts (CTA-861 HDR static metadata) and its
//! variable refresh rate range (HDMI 2.1 VRR or AMD FreeSync).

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
    pub pq: bool,  // SMPTE ST 2084 (HDR10)
    pub hlg: bool, // ARIB STD-B67
    /// Desired max luminance in cd/m², if the TV reports it.
    pub max_luminance: Option<f32>,
}

#[derive(Debug, PartialEq)]
pub enum EdidError {
    TooShort,
    BadHeader,
    BadChecksum(usize),
}

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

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

    // Display descriptors at 54, 72, 90, 108; tag 0xFC is the product name.
    // 0xFD is the range limits descriptor.
    let mut name = None;
    let mut range_limits = None;
    for off in [54, 72, 90, 108] {
        let d = &data[off..off + 18];
        if d[0] == 0 && d[1] == 0 && d[3] == 0xfc {
            let text: String = d[5..18].iter().take_while(|&&b| b != 0x0a).map(|&b| b as char).collect();
            name = Some(text.trim_end().to_string());
        }
        if d[0] == 0 && d[1] == 0 && d[3] == 0xfd {
            // EDID 1.4 rate offsets: bit 1 adds 255 to the max, bits 1+0 to both.
            let max_off = if d[4] & 0x02 != 0 { 255.0 } else { 0.0 };
            let min_off = if d[4] & 0x03 == 0x03 { 255.0 } else { 0.0 };
            range_limits = Some((d[5] as f64 + min_off, d[6] as f64 + max_off));
        }
    }

    let mut hdr = HdrSupport::default();
    let mut vrr = None;
    let extensions = data[126] as usize;
    for i in 1..=extensions {
        let Some(block) = data.get(i * 128..(i + 1) * 128) else { break };
        if block[0] == 0x02 {
            parse_cta(block, &mut hdr, &mut vrr);
        }
    }

    Ok(Edid { manufacturer, product_code, name, hdr, vrr, range_limits })
}

/// HDMI Forum VSDB payload (after the OUI): byte 8 holds VRRmin (bits 5..0)
/// and VRRmax bits 9..8 (bits 7..6), byte 9 VRRmax bits 7..0. Checked
/// against edid-decode.
fn hdmi_forum_vrr(p: &[u8]) -> Option<VrrRange> {
    let (b8, b9) = (*p.get(8)?, *p.get(9)?);
    let min = (b8 & 0x3f) as f64;
    let max = (((b8 as u16 & 0xc0) << 2) | b9 as u16) as f64;
    (min > 0.0).then_some(VrrRange { min_hz: min, max_hz: (max > 0.0).then_some(max), source: VrrSource::HdmiForum })
}

/// AMD VSDB payload: bytes 5 and 6 are the FreeSync minimum and maximum.
fn freesync_vrr(p: &[u8]) -> Option<VrrRange> {
    let (min, max) = (*p.get(5)? as f64, *p.get(6)? as f64);
    (min > 0.0 && max > min).then_some(VrrRange { min_hz: min, max_hz: Some(max), source: VrrSource::FreeSync })
}

fn parse_cta(block: &[u8], hdr: &mut HdrSupport, vrr: &mut Option<VrrRange>) {
    let dtd_start = (block[2] as usize).min(127);
    let mut i = 4;
    while i < dtd_start {
        let tag = block[i] >> 5;
        let len = (block[i] & 0x1f) as usize;
        let payload = &block[(i + 1).min(dtd_start)..(i + 1 + len).min(dtd_start)];
        // Vendor-specific data blocks: HDMI 2.1 VRR wins over FreeSync.
        if tag == 3 && payload.len() >= 3 {
            match payload[..3] {
                [0xd8, 0x5d, 0xc4] => {
                    if let Some(r) = hdmi_forum_vrr(payload) {
                        *vrr = Some(r);
                    }
                }
                [0x1a, 0x00, 0x00] if vrr.is_none() => *vrr = freesync_vrr(payload),
                _ => {}
            }
        }
        // Extended tag 6: HDR static metadata data block.
        if tag == 7 && payload.len() >= 3 && payload[0] == 0x06 {
            let eotf = payload[1];
            hdr.pq = eotf & 0x04 != 0;
            hdr.hlg = eotf & 0x08 != 0;
            if let Some(&cv) = payload.get(3) {
                if cv != 0 {
                    hdr.max_luminance = Some(50.0 * 2f32.powf(cv as f32 / 32.0));
                }
            }
        }
        i += 1 + len;
    }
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
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../external/board/qemu/firmware/edid/tvos-tv.bin");
        let e = parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(e.manufacturer, "TVS");
        assert_eq!(e.name.as_deref(), Some("TVOS Test TV"));
        assert!(e.hdr.pq && e.hdr.hlg);
        assert_eq!(e.vrr, Some(VrrRange { min_hz: 48.0, max_hz: None, source: VrrSource::HdmiForum }));
        assert_eq!(e.range_limits, Some((23.0, 121.0)));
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
        assert_eq!(e.vrr, Some(VrrRange { min_hz: 48.0, max_hz: Some(120.0), source: VrrSource::HdmiForum }));
    }

    #[test]
    fn parses_freesync_range() {
        // edid-decode: "Minimum Refresh Rate: 48 Hz, Maximum Refresh Rate: 60 Hz".
        let amd = [0x68, 0x1a, 0x00, 0x00, 0x01, 0x01, 48, 60, 0x00];
        let e = parse(&with_cta_block(&amd)).unwrap();
        assert_eq!(e.vrr, Some(VrrRange { min_hz: 48.0, max_hz: Some(60.0), source: VrrSource::FreeSync }));
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut s = sample();
        s[20] ^= 0xff;
        assert_eq!(parse(&s), Err(EdidError::BadChecksum(0)));
    }
}
