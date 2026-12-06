//! HDR output: the signal the TV is told about (`HDR_OUTPUT_METADATA`) and
//! SDR pictures inside an HDR signal.
//!
//! While HDR video plays the TV gets an HDR signal and the scanout buffers
//! are 10-bit (XRGB2101010) BT.2020, PQ or HLG. The video's frames are put
//! there as they are; the UI over them (controls, toasts) is SDR, so it is
//! converted: BT.709 to BT.2020, with SDR white at HDR reference white
//! (BT.2408: 203 nits in PQ, 75% in HLG), as a TV shows SDR in HDR mode.

/// The HDR transfer the TV is switched to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eotf {
    /// SMPTE ST 2084 (HDR10).
    Pq,
    /// ARIB STD-B67 (Hybrid Log-Gamma).
    Hlg,
}

/// What the content says about its mastering (SMPTE ST 2086) and light
/// levels (CTA-861.3). Zero means unknown, which the TV accepts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mastering {
    /// CIE 1931 xy of the mastering display's red, green and blue.
    pub primaries: [(f64, f64); 3],
    pub white: (f64, f64),
    /// Its peak and black, in nits.
    pub max_nits: f64,
    pub min_nits: f64,
    /// Brightest pixel and brightest frame average of the content, nits.
    pub max_cll: u32,
    pub max_fall: u32,
}

/// SDR white in an HDR signal (ITU-R BT.2408), in nits.
pub const SDR_WHITE_NITS: f64 = 203.0;

/// The `HDR_OUTPUT_METADATA` blob: `struct hdr_output_metadata` (uapi
/// drm_mode.h), a static metadata type 1 infoframe (CTA-861-G).
pub fn output_metadata(eotf: Eotf, m: &Mastering) -> [u8; 32] {
    let mut b = [0u8; 32];
    // u32 metadata_type = HDMI_STATIC_METADATA_TYPE1 (0), then the frame.
    b[4] = match eotf {
        Eotf::Pq => 2,  // SMPTE ST 2084
        Eotf::Hlg => 3, // HLG
    };
    b[5] = 0; // static metadata descriptor type 1
    let mut put = |at: usize, v: f64| {
        b[at..at + 2].copy_from_slice(&(v.round().clamp(0.0, 65535.0) as u16).to_le_bytes())
    };
    // Chromaticities in units of 0.00002; luminances in nits, black in 0.0001.
    for (i, (x, y)) in m.primaries.iter().enumerate() {
        put(6 + i * 4, x * 50000.0);
        put(8 + i * 4, y * 50000.0);
    }
    put(18, m.white.0 * 50000.0);
    put(20, m.white.1 * 50000.0);
    put(22, m.max_nits);
    put(24, m.min_nits * 10000.0);
    put(26, m.max_cll as f64);
    put(28, m.max_fall as f64);
    b
}

/// A 10-bit pixel (XRGB2101010, as `u32`) from its components.
pub fn pack10(r: u16, g: u16, b: u16) -> u32 {
    (r as u32 & 0x3ff) << 20 | (g as u32 & 0x3ff) << 10 | (b as u32 & 0x3ff)
}

fn unpack10(p: u32) -> [u32; 3] {
    [(p >> 20) & 0x3ff, (p >> 10) & 0x3ff, p & 0x3ff]
}

/// Entries of the encoding table, indexed by sqrt(linear light).
const N: usize = 4096;

/// SDR (8-bit BT.709 XRGB, gamma 2.4) to 10-bit BT.2020 in an HDR signal.
pub struct SdrInHdr {
    pub eotf: Eotf,
    /// 8-bit code to linear light, 0..1 of SDR white.
    lin: [f32; 256],
    /// sqrt(linear light, 0..1 of SDR white) to a 10-bit code.
    enc: Vec<u16>,
}

fn pq_encode(nits: f64) -> f64 {
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (
        3424.0 / 4096.0,
        2413.0 / 4096.0 * 32.0,
        2392.0 / 4096.0 * 32.0,
    );
    let y = (nits / 10000.0).max(0.0).powf(m1);
    ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2)
}

fn hlg_encode(scene: f64) -> f64 {
    let (a, b, c) = (0.17883277, 0.28466892, 0.55991073);
    if scene <= 1.0 / 12.0 {
        (3.0 * scene.max(0.0)).sqrt()
    } else {
        a * (12.0 * scene - b).ln() + c
    }
}

/// HLG scene light that encodes to 75% (SDR white, BT.2408).
const HLG_SDR_WHITE: f64 = 0.2647;

impl SdrInHdr {
    pub fn new(eotf: Eotf) -> Self {
        let lin = std::array::from_fn(|i| (i as f64 / 255.0).powf(2.4) as f32);
        let enc = (0..N)
            .map(|i| {
                let s = i as f64 / (N - 1) as f64;
                let x = s * s;
                let v = match eotf {
                    Eotf::Pq => pq_encode(x * SDR_WHITE_NITS),
                    Eotf::Hlg => hlg_encode(x * HLG_SDR_WHITE),
                };
                (v * 1023.0).round().clamp(0.0, 1023.0) as u16
            })
            .collect();
        Self { eotf, lin, enc }
    }

    fn encode(&self, x: f32) -> u16 {
        let i = (x.clamp(0.0, 1.0).sqrt() * (N - 1) as f32 + 0.5) as usize;
        self.enc[i.min(N - 1)]
    }

    /// One SDR colour as 10-bit components of the HDR signal.
    pub fn components(&self, r: u8, g: u8, b: u8) -> [u16; 3] {
        let (r, g, b) = (
            self.lin[r as usize],
            self.lin[g as usize],
            self.lin[b as usize],
        );
        // BT.709 to BT.2020 primaries (BT.2087), in linear light.
        [
            self.encode(0.6274 * r + 0.3293 * g + 0.0433 * b),
            self.encode(0.0691 * r + 0.9195 * g + 0.0114 * b),
            self.encode(0.0164 * r + 0.0880 * g + 0.8956 * b),
        ]
    }

    /// One XRGB8888 pixel as XRGB2101010.
    pub fn pixel(&self, xrgb: u32) -> u32 {
        let [r, g, b] = self.components((xrgb >> 16) as u8, (xrgb >> 8) as u8, xrgb as u8);
        pack10(r, g, b)
    }

    /// A row of XRGB8888 into XRGB2101010. Runs of one colour (most of a
    /// UI) are converted once.
    pub fn convert_row(&self, src: &[u32], dst: &mut [u32]) {
        let mut last = (u32::MAX, 0);
        for (d, &s) in dst.iter_mut().zip(src) {
            if s & 0xff_ffff != last.0 {
                last = (s & 0xff_ffff, self.pixel(s));
            }
            *d = last.1;
        }
    }

    /// A premultiplied SDR pixel (the UI) over a 10-bit HDR one (the
    /// video), blended in the signal's own (perceptual) code values.
    pub fn blend(&self, (r, g, b, a): (u8, u8, u8, u8), under: u32) -> u32 {
        match a {
            0 => under,
            255 => {
                let [r, g, b] = self.components(r, g, b);
                pack10(r, g, b)
            }
            a => {
                let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                let c = self.components(un(r), un(g), un(b));
                let u = unpack10(under);
                let mix = |i: usize| {
                    ((c[i] as u32 * a as u32 + u[i] * (255 - a as u32) + 127) / 255) as u16
                };
                pack10(mix(0), mix(1), mix(2))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infoframe_layout() {
        // BT.2020 primaries, D65, a 1000-nit mastering display.
        let m = Mastering {
            primaries: [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)],
            white: (0.3127, 0.3290),
            max_nits: 1000.0,
            min_nits: 0.005,
            max_cll: 1200,
            max_fall: 400,
        };
        let b = output_metadata(Eotf::Pq, &m);
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        assert_eq!(&b[..4], &[0, 0, 0, 0], "static metadata type 1");
        assert_eq!((b[4], b[5]), (2, 0), "ST 2084");
        assert_eq!((u16_at(6), u16_at(8)), (35400, 14600), "red");
        assert_eq!((u16_at(18), u16_at(20)), (15635, 16450), "D65");
        assert_eq!(
            (u16_at(22), u16_at(24), u16_at(26), u16_at(28)),
            (1000, 50, 1200, 400)
        );
        assert_eq!(output_metadata(Eotf::Hlg, &Mastering::default())[4], 3);
    }

    #[test]
    fn sdr_white_sits_at_reference_white() {
        // 203 nits is PQ 58%; HLG puts SDR white at 75%.
        let pq = SdrInHdr::new(Eotf::Pq);
        let [r, g, b] = pq.components(255, 255, 255);
        assert!(
            (r as i32 - 593).abs() <= 2 && r == g && g == b,
            "{r} {g} {b}"
        );
        assert_eq!(pq.components(0, 0, 0), [0, 0, 0]);
        let [r, ..] = SdrInHdr::new(Eotf::Hlg).components(255, 255, 255);
        assert!((r as i32 - 767).abs() <= 2, "{r}");
        // Pure SDR red is inside BT.2020: some green and blue in its mix.
        let [r, g, b] = pq.components(255, 0, 0);
        assert!(r > g && g > 0 && b > 0);
    }

    #[test]
    fn ui_blends_over_hdr_video() {
        let pq = SdrInHdr::new(Eotf::Pq);
        let video = pack10(800, 400, 100);
        assert_eq!(pq.blend((0, 0, 0, 0), video), video);
        assert_eq!(pq.blend((255, 255, 255, 255), video), pq.pixel(0xffffff));
        // Half-transparent black: 127/255 of the video's code values.
        assert_eq!(unpack10(pq.blend((0, 0, 0, 128), video)), [398, 199, 50]);
        // Rows convert like single pixels.
        let src = [0x000000, 0xffffff, 0xffffff, 0x336699];
        let mut dst = [0u32; 4];
        pq.convert_row(&src, &mut dst);
        assert_eq!(dst, src.map(|p| pq.pixel(p)));
    }
}
