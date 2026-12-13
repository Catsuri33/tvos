//! GUID partition tables (UEFI 2.10, chapter 5.3).
//!
//! Growing writes the new backup (entries, then header) at the disk's new
//! end before the primary, entries and header together: a power cut at any
//! point leaves a primary that is either the old one, whole, or the new one,
//! and running the grow again finishes the job.

use super::*;

pub const SIGNATURE: &[u8; 8] = b"EFI PART";
const HEADER_SIZE: usize = 92;

#[derive(Debug, Clone)]
pub struct Gpt {
    /// Logical sector size in bytes (512 on every disk Matte ships on).
    pub sector: u64,
    /// The primary header sector, as read.
    header: Vec<u8>,
    /// The entry array, as read.
    entries: Vec<u8>,
}

impl Gpt {
    /// The primary table. A bad primary is an error: the boards' firmware
    /// would have repaired it from the backup before Linux runs, and init
    /// doesn't guess.
    pub fn read<D: Read + Seek>(d: &mut D, sector: u64) -> io::Result<Gpt> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("GPT: {what}"));
        let header = read_at(d, sector, sector as usize)?;
        if &header[0..8] != SIGNATURE {
            return Err(bad("no signature"));
        }
        let size = le32(&header, 12) as usize;
        if !(HEADER_SIZE..=sector as usize).contains(&size) {
            return Err(bad("odd header size"));
        }
        let mut h = header[..size].to_vec();
        let crc = le32(&h, 16);
        h[16..20].fill(0);
        if crc32(&h) != crc {
            return Err(bad("header checksum"));
        }
        let (count, entry) = (le32(&header, 80) as usize, le32(&header, 84) as usize);
        if !(128..=4096).contains(&entry) || count == 0 || count * entry > 1 << 20 {
            return Err(bad("odd entry array"));
        }
        let entries = read_at(d, le64(&header, 72) * sector, count * entry)?;
        if crc32(&entries) != le32(&header, 88) {
            return Err(bad("entry array checksum"));
        }
        Ok(Gpt {
            sector,
            header,
            entries,
        })
    }

    fn entry_size(&self) -> usize {
        le32(&self.header, 84) as usize
    }

    pub fn first_usable(&self) -> u64 {
        le64(&self.header, 40)
    }

    pub fn last_usable(&self) -> u64 {
        le64(&self.header, 48)
    }

    pub fn backup_lba(&self) -> u64 {
        le64(&self.header, 32)
    }

    /// The partitions in use, by number.
    pub fn partitions(&self) -> Vec<Partition> {
        self.entries
            .chunks(self.entry_size())
            .enumerate()
            .filter(|(_, e)| e[0..16] != [0u8; 16])
            .map(|(i, e)| {
                let name: Vec<u16> = (0..36)
                    .map(|k| le16(e, 56 + 2 * k))
                    .take_while(|&c| c != 0)
                    .collect();
                Partition {
                    number: i as u32 + 1,
                    first: le64(e, 32),
                    last: le64(e, 40),
                    name: String::from_utf16_lossy(&name),
                    guid: e[16..32].try_into().unwrap(),
                }
            })
            .collect()
    }

    /// Grow the partition that ends last to the end of a disk of
    /// `disk_sectors`, moving the backup table there.
    pub fn grow_last<D: Read + Write + Seek>(
        &mut self,
        d: &mut D,
        disk_sectors: u64,
        align: u64,
    ) -> io::Result<Grown> {
        let parts = self.partitions();
        let last = parts
            .iter()
            .max_by_key(|p| p.last)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "GPT: no partitions"))?;
        let entry_sectors = (self.entries.len() as u64).div_ceil(self.sector);
        let backup = disk_sectors - 1;
        let old_backup = self.backup_lba();
        if backup < old_backup || backup < entry_sectors + 2 + last.last {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "GPT: the disk is smaller than its table says",
            ));
        }
        let last_usable = backup - entry_sectors - 1;
        let end = aligned_end(last.last, last_usable, align);
        if backup == old_backup && end == last.last {
            return Ok(Grown {
                number: last.number,
                first: last.first,
                last: last.last,
                changed: false,
            });
        }
        let at = (last.number as usize - 1) * self.entry_size();
        self.entries[at + 40..at + 48].copy_from_slice(&end.to_le_bytes());
        let entries_crc = crc32(&self.entries);
        // The backup: same entries, header pointing the other way.
        let backup_entries_lba = backup - entry_sectors;
        let mut bh = self.header.clone();
        put64(&mut bh, 24, backup);
        put64(&mut bh, 32, 1);
        put64(&mut bh, 48, last_usable);
        put64(&mut bh, 72, backup_entries_lba);
        put32(&mut bh, 88, entries_crc);
        seal(&mut bh);
        write_at(d, backup_entries_lba * self.sector, &self.entries)?;
        write_at(d, backup * self.sector, &bh)?;
        // The primary, header and entries in one write.
        let mut ph = self.header.clone();
        put64(&mut ph, 32, backup);
        put64(&mut ph, 48, last_usable);
        put32(&mut ph, 88, entries_crc);
        seal(&mut ph);
        let primary_entries = le64(&ph, 72);
        if primary_entries == 2 {
            let mut both = ph.clone();
            both.extend_from_slice(&self.entries);
            write_at(d, self.sector, &both)?;
        } else {
            write_at(d, primary_entries * self.sector, &self.entries)?;
            write_at(d, self.sector, &ph)?;
        }
        self.header = ph;
        // The protective MBR covers the whole disk again.
        mbr::Mbr::read(d)?.cover_disk(d, disk_sectors)?;
        // The old backup header, now inside the partition: wiped, so
        // nothing mistakes it for a table.
        if old_backup < backup_entries_lba {
            let sig = read_at(d, old_backup * self.sector, 8)?;
            if sig == SIGNATURE {
                write_at(d, old_backup * self.sector, &vec![0u8; self.sector as usize])?;
            }
        }
        Ok(Grown {
            number: last.number,
            first: last.first,
            last: end,
            changed: true,
        })
    }
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// Recompute a header's checksum.
fn seal(h: &mut [u8]) {
    let size = le32(h, 12) as usize;
    h[16..20].fill(0);
    let crc = crc32(&h[..size]);
    put32(h, 16, crc);
}

/// A GUID as text, from its on-disk (mixed endian) form.
pub fn guid_string(g: &[u8; 16]) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
        u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
        u16::from_le_bytes([g[4], g[5]]),
        u16::from_le_bytes([g[6], g[7]]),
        g[8],
        g[9],
        g[10..].iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

#[doc(hidden)]
/// Build a GPT disk image in memory, for tests here and in other crates:
/// `parts` as (name, first, last) sectors, 512-byte sectors, 128 entries.
pub fn test_image(disk_sectors: u64, parts: &[(&str, u64, u64)]) -> Vec<u8> {
    let s = 512usize;
    let mut img = vec![0u8; disk_sectors as usize * s];
    let mut entries = vec![0u8; 128 * 128];
    for (i, (name, first, last)) in parts.iter().enumerate() {
        let e = &mut entries[i * 128..(i + 1) * 128];
        e[0..16].copy_from_slice(&[0xAF; 16]);
        e[16..32].copy_from_slice(&[i as u8 + 1; 16]);
        e[32..40].copy_from_slice(&first.to_le_bytes());
        e[40..48].copy_from_slice(&last.to_le_bytes());
        for (k, c) in name.encode_utf16().enumerate() {
            e[56 + 2 * k..58 + 2 * k].copy_from_slice(&c.to_le_bytes());
        }
    }
    let ecrc = crc32(&entries);
    let header = |current: u64, backup: u64, entries_lba: u64| {
        let mut h = vec![0u8; s];
        h[0..8].copy_from_slice(SIGNATURE);
        put32(&mut h, 8, 0x0001_0000);
        put32(&mut h, 12, HEADER_SIZE as u32);
        put64(&mut h, 24, current);
        put64(&mut h, 32, backup);
        put64(&mut h, 40, 34);
        put64(&mut h, 48, disk_sectors - 34);
        h[56..72].copy_from_slice(&[0x42; 16]);
        put64(&mut h, 72, entries_lba);
        put32(&mut h, 80, 128);
        put32(&mut h, 84, 128);
        put32(&mut h, 88, ecrc);
        seal(&mut h);
        h
    };
    let last = disk_sectors - 1;
    img[s..2 * s].copy_from_slice(&header(1, last, 2));
    img[2 * s..34 * s].copy_from_slice(&entries);
    let b = (last - 32) as usize * s;
    img[b..b + 32 * s].copy_from_slice(&entries);
    img[last as usize * s..].copy_from_slice(&header(last, 1, last - 32));
    // Protective MBR.
    img[446 + 4] = 0xEE;
    img[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    img[446 + 12..446 + 16].copy_from_slice(&((last).min(u32::MAX as u64) as u32).to_le_bytes());
    img[510] = 0x55;
    img[511] = 0xAA;
    img
}
