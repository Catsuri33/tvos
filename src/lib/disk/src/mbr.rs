//! MBR partition tables: four primary entries, 32-bit sector numbers. The
//! Raspberry Pi 3's boot ROM reads nothing else; on the other boards it is
//! GPT's protective MBR.

use super::*;

const ENTRIES: usize = 446;

#[derive(Debug, Clone)]
pub struct Mbr {
    sector0: Vec<u8>,
}

impl Mbr {
    pub fn read<D: Read + Seek>(d: &mut D) -> io::Result<Mbr> {
        let sector0 = read_at(d, 0, 512)?;
        if sector0[510..512] != [0x55, 0xAA] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "no partition table",
            ));
        }
        Ok(Mbr { sector0 })
    }

    fn entry(&self, i: usize) -> &[u8] {
        &self.sector0[ENTRIES + 16 * i..ENTRIES + 16 * (i + 1)]
    }

    /// A GPT's protective MBR: one entry of type 0xEE.
    pub fn is_protective(&self) -> bool {
        (0..4).any(|i| self.entry(i)[4] == 0xEE)
    }

    /// The disk signature (the `7476f533` of `PARTUUID=7476f533-02`).
    pub fn signature(&self) -> u32 {
        le32(&self.sector0, 440)
    }

    pub fn partitions(&self) -> Vec<Partition> {
        (0..4)
            .filter_map(|i| {
                let e = self.entry(i);
                let (first, count) = (le32(e, 8) as u64, le32(e, 12) as u64);
                (e[4] != 0 && count > 0).then(|| Partition {
                    number: i as u32 + 1,
                    first,
                    last: first + count - 1,
                    name: String::new(),
                    guid: [0; 16],
                })
            })
            .collect()
    }

    /// Grow the partition that ends last to the end of the disk (or of
    /// what 32-bit sector numbers reach). One sector written.
    pub fn grow_last<D: Write + Seek>(
        &mut self,
        d: &mut D,
        disk_sectors: u64,
        align: u64,
    ) -> io::Result<Grown> {
        let last = self
            .partitions()
            .into_iter()
            .max_by_key(|p| p.last)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MBR: no partitions"))?;
        let max = (disk_sectors - 1).min(u32::MAX as u64);
        if max < last.last {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MBR: the disk is smaller than its table says",
            ));
        }
        let end = aligned_end(last.last, max, align);
        let changed = end != last.last;
        if changed {
            let at = ENTRIES + 16 * (last.number as usize - 1);
            let count = (end + 1 - last.first) as u32;
            self.sector0[at + 12..at + 16].copy_from_slice(&count.to_le_bytes());
            // Past what CHS can say: the "use LBA" value.
            self.sector0[at + 5..at + 8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
            write_at(d, 0, &self.sector0)?;
        }
        Ok(Grown {
            number: last.number,
            first: last.first,
            last: end,
            changed,
        })
    }

    /// A protective MBR's entry made to cover a disk of `disk_sectors`.
    pub(crate) fn cover_disk<D: Write + Seek>(
        &mut self,
        d: &mut D,
        disk_sectors: u64,
    ) -> io::Result<()> {
        let Some(i) = (0..4).find(|&i| self.entry(i)[4] == 0xEE) else {
            return Ok(());
        };
        let at = ENTRIES + 16 * i;
        let count = (disk_sectors - 1).min(u32::MAX as u64) as u32;
        if le32(&self.sector0, at + 12) == count {
            return Ok(());
        }
        self.sector0[at + 12..at + 16].copy_from_slice(&count.to_le_bytes());
        write_at(d, 0, &self.sector0)
    }
}

#[doc(hidden)]
/// An MBR disk image in memory, for tests: `parts` as (type, first, last).
pub fn test_image(disk_sectors: u64, signature: u32, parts: &[(u8, u64, u64)]) -> Vec<u8> {
    let mut img = vec![0u8; disk_sectors as usize * 512];
    img[440..444].copy_from_slice(&signature.to_le_bytes());
    for (i, (kind, first, last)) in parts.iter().enumerate() {
        let at = ENTRIES + 16 * i;
        img[at + 4] = *kind;
        img[at + 8..at + 12].copy_from_slice(&(*first as u32).to_le_bytes());
        img[at + 12..at + 16].copy_from_slice(&((last + 1 - first) as u32).to_le_bytes());
    }
    img[510] = 0x55;
    img[511] = 0xAA;
    img
}
