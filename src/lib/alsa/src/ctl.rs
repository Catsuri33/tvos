//! ALSA control interface (`/dev/snd/controlCN`): the card's switches,
//! volumes and jack states, read and written with the kernel's ioctls
//! (no alsa-lib). Struct layouts are those of `<sound/asound.h>` on 64-bit
//! Linux, checked against the C headers.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;

const ID_SIZE: usize = 64; // struct snd_ctl_elem_id
const ID_NAME: usize = 16;
const LIST_SIZE: usize = 80; // struct snd_ctl_elem_list
const INFO_SIZE: usize = 272; // struct snd_ctl_elem_info
const VALUE_SIZE: usize = 1224; // struct snd_ctl_elem_value
const VALUE_DATA: usize = 72; // long integer[128]

const IOCTL_ELEM_LIST: libc::c_ulong = 0xc050_5510;
const IOCTL_ELEM_INFO: libc::c_ulong = 0xc110_5511;
const IOCTL_ELEM_READ: libc::c_ulong = 0xc4c8_5512;
const IOCTL_ELEM_WRITE: libc::c_ulong = 0xc4c8_5513;
const IOCTL_SUBSCRIBE_EVENTS: libc::c_ulong = 0xc004_5516; // _IOWR('U', 0x16, int)
const IOCTL_TLV_READ: libc::c_ulong = 0xc008_551a; // _IOWR('U', 0x1a, struct snd_ctl_tlv)
const EVENT_SIZE: usize = 64; // struct snd_ctl_event

pub const IFACE_CARD: i32 = 0;
pub const IFACE_MIXER: i32 = 2;
pub const TYPE_BOOLEAN: i32 = 1;
pub const TYPE_INTEGER: i32 = 2;

/// One control element.
#[derive(Debug, Clone, PartialEq)]
pub struct Elem {
    pub numid: u32,
    pub iface: i32,
    pub name: String,
}

/// What a control holds: its type, how many values, and the range of an
/// integer control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Info {
    pub kind: i32,
    pub count: u32,
    pub min: i64,
    pub max: i64,
}

pub struct Ctl {
    file: File,
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_ne_bytes(b[off..off + 4].try_into().unwrap())
}

fn i64_at(b: &[u8], off: usize) -> i64 {
    i64::from_ne_bytes(b[off..off + 8].try_into().unwrap())
}

impl Ctl {
    pub fn open(card: u32) -> io::Result<Self> {
        Ok(Self {
            file: OpenOptions::new()
                .read(true)
                .write(true)
                .open(format!("/dev/snd/controlC{card}"))?,
        })
    }

    /// The card's controls, to be told when any of them changes (a jack
    /// plugged, an HDMI sink's ELD): the file becomes readable, see
    /// `drain_events`.
    pub fn events(card: u32) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("/dev/snd/controlC{card}"))?;
        let c = Self { file };
        let mut on: libc::c_int = 1;
        if unsafe { libc::ioctl(c.file.as_raw_fd(), IOCTL_SUBSCRIBE_EVENTS, &mut on) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(c)
    }

    /// Read the pending events (opened with `events`); how many there were.
    pub fn drain_events(&self) -> usize {
        let mut buf = [0u8; EVENT_SIZE * 32];
        let mut n = 0;
        loop {
            let r =
                unsafe { libc::read(self.file.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if r <= 0 {
                return n;
            }
            n += r as usize / EVENT_SIZE;
        }
    }

    fn ioctl(&self, req: libc::c_ulong, buf: &mut [u8]) -> io::Result<()> {
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), req, buf.as_mut_ptr()) };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Every control of the card.
    pub fn list(&self) -> io::Result<Vec<Elem>> {
        let mut list = [0u8; LIST_SIZE];
        self.ioctl(IOCTL_ELEM_LIST, &mut list)?;
        let count = u32_at(&list, 12) as usize;
        let mut ids = vec![0u8; count * ID_SIZE];
        list[4..8].copy_from_slice(&(count as u32).to_ne_bytes()); // space
        list[16..24].copy_from_slice(&(ids.as_mut_ptr() as u64).to_ne_bytes()); // pids
        self.ioctl(IOCTL_ELEM_LIST, &mut list)?;
        let used = u32_at(&list, 8) as usize;
        Ok(ids
            .chunks(ID_SIZE)
            .take(used)
            .map(|id| {
                let name = &id[ID_NAME..ID_NAME + 44];
                let end = name.iter().position(|&b| b == 0).unwrap_or(44);
                Elem {
                    numid: u32_at(id, 0),
                    iface: u32_at(id, 4) as i32,
                    name: String::from_utf8_lossy(&name[..end]).into_owned(),
                }
            })
            .collect())
    }

    pub fn info(&self, numid: u32) -> io::Result<Info> {
        let mut b = [0u8; INFO_SIZE];
        b[0..4].copy_from_slice(&numid.to_ne_bytes());
        self.ioctl(IOCTL_ELEM_INFO, &mut b)?;
        Ok(Info {
            kind: u32_at(&b, 64) as i32,
            count: u32_at(&b, 72),
            min: i64_at(&b, 80),
            max: i64_at(&b, 88),
        })
    }

    /// The values of a boolean or integer control.
    pub fn read(&self, numid: u32, count: u32) -> io::Result<Vec<i64>> {
        let mut b = vec![0u8; VALUE_SIZE];
        b[0..4].copy_from_slice(&numid.to_ne_bytes());
        self.ioctl(IOCTL_ELEM_READ, &mut b)?;
        Ok((0..count.min(128) as usize)
            .map(|i| i64_at(&b, VALUE_DATA + 8 * i))
            .collect())
    }

    /// The TLV data of a control (`<sound/tlv.h>`): for a volume, its
    /// scale in decibels, see `zero_db_value`.
    pub fn tlv(&self, numid: u32) -> io::Result<Vec<u32>> {
        const WORDS: usize = 1024;
        let mut b = vec![0u8; 4 * (2 + WORDS)];
        b[0..4].copy_from_slice(&numid.to_ne_bytes());
        b[4..8].copy_from_slice(&(4 * WORDS as u32).to_ne_bytes());
        self.ioctl(IOCTL_TLV_READ, &mut b)?;
        let words: Vec<u32> = b[8..].chunks(4).map(|w| u32_at(w, 0)).collect();
        let len = 2 + words.get(1).map_or(0, |l| *l as usize / 4);
        Ok(words[..len.min(WORDS)].to_vec())
    }

    pub fn write(&self, numid: u32, values: &[i64]) -> io::Result<()> {
        let mut b = vec![0u8; VALUE_SIZE];
        b[0..4].copy_from_slice(&numid.to_ne_bytes());
        for (i, v) in values.iter().take(128).enumerate() {
            b[VALUE_DATA + 8 * i..VALUE_DATA + 8 * i + 8].copy_from_slice(&v.to_ne_bytes());
        }
        self.ioctl(IOCTL_ELEM_WRITE, &mut b)
    }
}

const TLVT_CONTAINER: u32 = 0;
const TLVT_DB_SCALE: u32 = 1;
const TLVT_DB_LINEAR: u32 = 2;
const TLVT_DB_RANGE: u32 = 3;
const TLVT_DB_MINMAX: u32 = 4;
const TLVT_DB_MINMAX_MUTE: u32 = 5;
const TLV_DB_SCALE_MUTE: u32 = 0x1_0000;

/// The first TLV record of `tlv` (type, payload) and what follows it.
fn tlv_record(tlv: &[u32]) -> Option<(u32, &[u32], &[u32])> {
    let kind = *tlv.first()?;
    let words = (*tlv.get(1)? as usize).div_ceil(4);
    let payload = tlv.get(2..2 + words)?;
    Some((kind, payload, &tlv[2 + words..]))
}

/// The gain, in hundredths of a dB, of an integer control whose values run
/// `min..=max` and whose TLV data is `tlv`, at `value`. Muted is
/// `f64::NEG_INFINITY`. `None` when `tlv` carries no dB scale.
pub fn db_at(tlv: &[u32], min: i64, max: i64, value: i64) -> Option<f64> {
    let (kind, p, _) = tlv_record(tlv)?;
    let int = |i: usize| p.get(i).map(|&w| w as i32 as f64);
    let span = (max - min).max(1) as f64;
    let at = (value - min) as f64;
    match kind {
        TLVT_CONTAINER => {
            let mut rest = p;
            while let Some((_, _, next)) = tlv_record(rest) {
                if let Some(db) = db_at(rest, min, max, value) {
                    return Some(db);
                }
                rest = next;
            }
            None
        }
        TLVT_DB_SCALE => {
            let step = (*p.get(1)? & 0xffff) as f64;
            if value <= min && p[1] & TLV_DB_SCALE_MUTE != 0 {
                return Some(f64::NEG_INFINITY);
            }
            Some(int(0)? + at * step)
        }
        TLVT_DB_MINMAX | TLVT_DB_MINMAX_MUTE => {
            if value <= min && kind == TLVT_DB_MINMAX_MUTE {
                return Some(f64::NEG_INFINITY);
            }
            Some(int(0)? + (int(1)? - int(0)?) * at / span)
        }
        TLVT_DB_LINEAR => {
            // Even in amplitude between the two ends, as alsa-lib reads it.
            let amp = |db: f64| 10f64.powf(db / 2000.0);
            let (lo, hi) = (amp(int(0)?), amp(int(1)?));
            Some(2000.0 * (lo + (hi - lo) * at / span).log10())
        }
        TLVT_DB_RANGE => {
            let mut rest = p;
            while rest.len() >= 4 {
                let (lo, hi) = (rest[0] as i32 as i64, rest[1] as i32 as i64);
                let inner = &rest[2..];
                if (lo..=hi).contains(&value) {
                    return db_at(inner, lo, hi, value);
                }
                rest = tlv_record(inner)?.2;
            }
            None
        }
        _ => None,
    }
}

/// The value of an integer control (`min..=max`, scale `tlv`) that plays at
/// full level without boosting: the highest at or below 0 dB. `None` when
/// the control has no dB scale.
pub fn zero_db_value(tlv: &[u32], min: i64, max: i64) -> Option<i64> {
    let mut scaled = false;
    let mut best = None;
    for v in min..=max {
        if let Some(db) = db_at(tlv, min, max, v) {
            scaled = true;
            if db <= 0.0 {
                best = Some(v);
            }
        }
    }
    scaled.then(|| best.unwrap_or(min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hda_scale_tops_out_at_0_db() {
        // An HD-Audio amp: 0..87 in 0.75 dB steps from -64.5 dB, mute at 0.
        let tlv = [TLVT_DB_SCALE, 8, -6450i32 as u32, 75 | TLV_DB_SCALE_MUTE];
        assert_eq!(db_at(&tlv, 0, 87, 0), Some(f64::NEG_INFINITY));
        assert_eq!(db_at(&tlv, 0, 87, 87), Some(75.0));
        assert_eq!(zero_db_value(&tlv, 0, 87), Some(86));
    }

    #[test]
    fn boost_above_0_db_is_left_out() {
        // -46.5 dB .. +12 dB in 1.5 dB steps (0..39).
        let tlv = [TLVT_DB_SCALE, 8, -4650i32 as u32, 150];
        assert_eq!(zero_db_value(&tlv, 0, 39), Some(31));
    }

    #[test]
    fn minmax_linear_and_range() {
        let minmax = [TLVT_DB_MINMAX_MUTE, 8, -5000i32 as u32, 1000];
        assert_eq!(db_at(&minmax, 0, 60, 0), Some(f64::NEG_INFINITY));
        assert_eq!(zero_db_value(&minmax, 0, 60), Some(50));
        let linear = [TLVT_DB_LINEAR, 8, -9999999i32 as u32, 0];
        assert_eq!(zero_db_value(&linear, 0, 255), Some(255));
        assert!(db_at(&linear, 0, 255, 128).unwrap() < -500.0);
        // 0..9: -30 dB in 3 dB steps; 10..20: 0 dB to +10 dB.
        let range = [
            TLVT_DB_RANGE,
            48,
            0,
            9,
            TLVT_DB_SCALE,
            8,
            -3000i32 as u32,
            300,
            10,
            20,
            TLVT_DB_SCALE,
            8,
            0,
            100,
        ];
        assert_eq!(db_at(&range, 0, 20, 9), Some(-300.0));
        assert_eq!(zero_db_value(&range, 0, 20), Some(10));
        let container = [TLVT_CONTAINER, 16, TLVT_DB_SCALE, 8, -1000i32 as u32, 100];
        assert_eq!(zero_db_value(&container, 0, 20), Some(10));
    }

    #[test]
    fn no_db_scale() {
        assert_eq!(zero_db_value(&[], 0, 10), None);
        assert_eq!(zero_db_value(&[0x101, 8, 3, 4], 0, 10), None);
    }

    /// Reads (never writes) the controls of this machine's card 0:
    /// `cargo test -p matte-alsa -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn dump_card0() {
        let c = super::Ctl::open(0).unwrap();
        for e in c.list().unwrap() {
            let i = c.info(e.numid).unwrap();
            let v = if i.kind <= super::TYPE_INTEGER {
                c.read(e.numid, i.count).unwrap()
            } else {
                vec![]
            };
            let zero = c
                .tlv(e.numid)
                .ok()
                .and_then(|t| super::zero_db_value(&t, i.min, i.max));
            println!(
                "{:3} iface {} {:40} type {} count {} range {}..{} = {:?} (0 dB at {:?})",
                e.numid, e.iface, e.name, i.kind, i.count, i.min, i.max, v, zero
            );
        }
        let outs = crate::analog_outputs(std::path::Path::new("/proc/asound"));
        println!("{outs:#?}");
    }
}

impl AsRawFd for Ctl {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.file.as_raw_fd()
    }
}
