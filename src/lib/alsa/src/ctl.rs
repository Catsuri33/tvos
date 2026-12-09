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

    pub fn write(&self, numid: u32, values: &[i64]) -> io::Result<()> {
        let mut b = vec![0u8; VALUE_SIZE];
        b[0..4].copy_from_slice(&numid.to_ne_bytes());
        for (i, v) in values.iter().take(128).enumerate() {
            b[VALUE_DATA + 8 * i..VALUE_DATA + 8 * i + 8].copy_from_slice(&v.to_ne_bytes());
        }
        self.ioctl(IOCTL_ELEM_WRITE, &mut b)
    }
}

#[cfg(test)]
mod tests {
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
            println!(
                "{:3} iface {} {:40} type {} count {} range {}..{} = {:?}",
                e.numid, e.iface, e.name, i.kind, i.count, i.min, i.max, v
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
