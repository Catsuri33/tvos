//! Partition tables and block devices, without parted, sfdisk or udev
//! (decision 0054).
//!
//! - [`gpt`]: read a GUID partition table, find a partition, and grow the
//!   last partition to the end of a disk that is larger than the image
//!   written to it (the backup header moved to the new end first);
//! - [`mbr`]: the same for an MBR table (the Raspberry Pi 3's);
//! - [`blockdev`]: sizes, `BLKPG_RESIZE_PARTITION`, and where a partition
//!   is in sysfs.
//!
//! Everything works on any `Read + Write + Seek`, so the edits are tested on
//! image files.

pub mod blockdev;
pub mod gpt;
pub mod mbr;

use std::io::{self, Read, Seek, SeekFrom, Write};

/// A partition, whatever the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    /// 1-based, as in `/dev/sda3`.
    pub number: u32,
    /// First sector.
    pub first: u64,
    /// Last sector, inclusive.
    pub last: u64,
    /// The GPT name ("system_a"); empty on MBR.
    pub name: String,
    /// The GPT unique partition GUID, as stored (mixed endian); zero on MBR.
    pub guid: [u8; 16],
}

impl Partition {
    pub fn sectors(&self) -> u64 {
        self.last + 1 - self.first
    }
}

/// What a grow did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grown {
    pub number: u32,
    pub first: u64,
    /// The new last sector, inclusive.
    pub last: u64,
    /// Whether the table changed (false: it already filled the disk).
    pub changed: bool,
}

/// Either table, as found on a disk.
#[derive(Debug, Clone)]
pub enum Table {
    Gpt(gpt::Gpt),
    Mbr(mbr::Mbr),
}

impl Table {
    /// The GPT if there is one (a protective MBR in front of it), else the
    /// MBR.
    pub fn read<D: Read + Seek>(d: &mut D, sector: u64) -> io::Result<Table> {
        let m = mbr::Mbr::read(d)?;
        if m.is_protective() {
            return gpt::Gpt::read(d, sector).map(Table::Gpt);
        }
        Ok(Table::Mbr(m))
    }

    pub fn partitions(&self) -> Vec<Partition> {
        match self {
            Table::Gpt(g) => g.partitions(),
            Table::Mbr(m) => m.partitions(),
        }
    }

    /// Grow the last partition to the end of a disk of `disk_sectors`,
    /// ends aligned down to `align` sectors, and write the table back.
    pub fn grow_last<D: Read + Write + Seek>(
        &mut self,
        d: &mut D,
        disk_sectors: u64,
        align: u64,
    ) -> io::Result<Grown> {
        match self {
            Table::Gpt(g) => g.grow_last(d, disk_sectors, align),
            Table::Mbr(m) => m.grow_last(d, disk_sectors, align),
        }
    }
}

pub(crate) fn read_at<D: Read + Seek>(d: &mut D, at: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0u8; len];
    d.seek(SeekFrom::Start(at))?;
    d.read_exact(&mut b)?;
    Ok(b)
}

pub(crate) fn write_at<D: Write + Seek>(d: &mut D, at: u64, b: &[u8]) -> io::Result<()> {
    d.seek(SeekFrom::Start(at))?;
    d.write_all(b)?;
    d.flush()
}

pub(crate) fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub(crate) fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub(crate) fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The last sector of a partition that starts at `first` and may end at
/// `max` at most, its end aligned down to `align` sectors (never before
/// `current`, the end it has now).
pub(crate) fn aligned_end(current: u64, max: u64, align: u64) -> u64 {
    let align = align.max(1);
    let end = (max + 1) / align * align;
    if end == 0 || end - 1 < current {
        current
    } else {
        end - 1
    }
}

/// CRC-32 (IEEE 802.3, the one GPT uses).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests;
