use super::*;
use std::io::Cursor;

const MIB: u64 = 2048; // sectors

/// The shipped layout, scaled down: boot, system_a, system_b, data.
fn shipped(disk: u64) -> Vec<u8> {
    gpt::test_image(
        disk,
        &[
            ("boot", MIB, 3 * MIB - 1),
            ("system_a", 3 * MIB, 5 * MIB - 1),
            ("system_b", 5 * MIB, 7 * MIB - 1),
            ("data", 7 * MIB, 8 * MIB - 1),
        ],
    )
}

/// The image written to a larger disk: the same bytes, zeros after.
fn on_disk(img: &[u8], disk_sectors: u64) -> Cursor<Vec<u8>> {
    let mut v = img.to_vec();
    v.resize(disk_sectors as usize * 512, 0);
    Cursor::new(v)
}

#[test]
fn crc32_known_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
}

#[test]
fn gpt_reads_the_shipped_layout() {
    let img = shipped(8 * MIB + 34);
    let t = Table::read(&mut Cursor::new(img), 512).unwrap();
    let p = t.partitions();
    assert!(matches!(t, Table::Gpt(_)));
    assert_eq!(
        p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["boot", "system_a", "system_b", "data"]
    );
    assert_eq!(p[3].number, 4);
    assert_eq!(p[1].sectors(), 2 * MIB);
    assert_eq!(gpt::guid_string(&[1; 16]), "01010101-0101-0101-0101-010101010101");
}

#[test]
fn gpt_grows_data_to_the_end_of_disks_of_several_sizes() {
    let img = shipped(8 * MIB + 34);
    for disk in [16 * MIB, 64 * MIB + 7, 300 * MIB + 1] {
        let mut d = on_disk(&img, disk);
        let mut t = Table::read(&mut d, 512).unwrap();
        let g = t.grow_last(&mut d, disk, MIB).unwrap();
        assert!(g.changed);
        assert_eq!((g.number, g.first), (4, 7 * MIB));
        // Aligned down, past the backup table's 33 sectors.
        assert_eq!((g.last + 1) % MIB, 0);
        assert!(g.last < disk - 33);
        assert!(disk - 33 - g.last <= MIB + 1);
        // Read back from the disk: both tables valid and the same.
        let t2 = gpt::Gpt::read(&mut d, 512).unwrap();
        assert_eq!(t2.partitions()[3].last, g.last);
        assert_eq!(t2.backup_lba(), disk - 1);
        assert_eq!(t2.last_usable(), disk - 34);
        let mut backup = d.get_ref()[(disk as usize - 1) * 512..].to_vec();
        assert_eq!(&backup[..8], gpt::SIGNATURE);
        backup[16..20].fill(0);
        let crc = crc32(&backup[..92]);
        assert_eq!(crc, u32::from_le_bytes(d.get_ref()[(disk as usize - 1) * 512 + 16..][..4].try_into().unwrap()));
        // The protective MBR covers the new disk.
        let m = mbr::Mbr::read(&mut d).unwrap();
        assert!(m.is_protective());
        // The old backup header is gone.
        let old = (8 * MIB + 33) as usize * 512;
        assert_ne!(&d.get_ref()[old..old + 8], gpt::SIGNATURE);
    }
}

#[test]
fn gpt_grow_runs_again_without_changing_anything() {
    let img = shipped(8 * MIB + 34);
    let disk = 32 * MIB;
    let mut d = on_disk(&img, disk);
    let mut t = Table::read(&mut d, 512).unwrap();
    let first = t.grow_last(&mut d, disk, MIB).unwrap();
    let after = d.get_ref().clone();
    let mut t = Table::read(&mut d, 512).unwrap();
    let again = t.grow_last(&mut d, disk, MIB).unwrap();
    assert!(!again.changed);
    assert_eq!(again.last, first.last);
    assert_eq!(&after, d.get_ref());
}

#[test]
fn gpt_on_a_disk_its_own_size_changes_nothing() {
    let disk = 8 * MIB + 34;
    let img = shipped(disk);
    let mut d = Cursor::new(img.clone());
    let mut t = Table::read(&mut d, 512).unwrap();
    let g = t.grow_last(&mut d, disk, MIB).unwrap();
    assert!(!g.changed);
    assert_eq!(&img, d.get_ref());
}

#[test]
fn gpt_power_cut_after_the_backup_leaves_the_old_primary() {
    // The backup is written first: a cut before the primary leaves the
    // old primary whole, and the next boot grows again from it.
    let img = shipped(8 * MIB + 34);
    let disk = 32 * MIB;
    let mut d = on_disk(&img, disk);
    let mut t = Table::read(&mut d, 512).unwrap();
    t.grow_last(&mut d, disk, MIB).unwrap();
    // Undo the primary (sectors 1..34) as if it had never been written.
    d.get_mut()[512..34 * 512].copy_from_slice(&img[512..34 * 512]);
    let mut t = Table::read(&mut d, 512).unwrap();
    assert_eq!(t.partitions()[3].last, 8 * MIB - 1);
    let g = t.grow_last(&mut d, disk, MIB).unwrap();
    assert!(g.changed);
    assert_eq!(gpt::Gpt::read(&mut d, 512).unwrap().partitions()[3].last, g.last);
}

#[test]
fn gpt_refuses_a_disk_smaller_than_its_table() {
    let img = shipped(8 * MIB + 34);
    let mut d = Cursor::new(img);
    let mut t = Table::read(&mut d, 512).unwrap();
    assert!(t.grow_last(&mut d, 4 * MIB, MIB).is_err());
}

#[test]
fn gpt_bad_checksum_is_refused() {
    let mut img = shipped(8 * MIB + 34);
    img[512 + 40] ^= 1;
    assert!(gpt::Gpt::read(&mut Cursor::new(img), 512).is_err());
}

#[test]
fn mbr_grows_entry_four() {
    let img = mbr::test_image(
        8 * MIB,
        0x7476_f533,
        &[
            (0x0C, MIB, 3 * MIB - 1),
            (0x83, 3 * MIB, 5 * MIB - 1),
            (0x83, 5 * MIB, 7 * MIB - 1),
            (0x83, 7 * MIB, 8 * MIB - 1),
        ],
    );
    for disk in [8 * MIB, 20 * MIB + 5, 100 * MIB] {
        let mut d = on_disk(&img, disk);
        let mut t = Table::read(&mut d, 512).unwrap();
        let Table::Mbr(m) = &t else { panic!("not MBR") };
        assert_eq!(m.signature(), 0x7476_f533);
        let g = t.grow_last(&mut d, disk, MIB).unwrap();
        assert_eq!(g.changed, disk > 8 * MIB + MIB);
        assert_eq!(g.number, 4);
        let p = Table::read(&mut d, 512).unwrap().partitions();
        assert_eq!(p[3].last, g.last);
        assert_eq!((p[3].last + 1) % MIB, 0);
        assert!(p[3].last < disk);
        // Again: nothing to do.
        let mut t = Table::read(&mut d, 512).unwrap();
        assert!(!t.grow_last(&mut d, disk, MIB).unwrap().changed);
    }
}

#[test]
fn mbr_stops_at_two_terabytes() {
    let img = mbr::test_image(8 * MIB, 1, &[(0x83, MIB, 8 * MIB - 1)]);
    let mut m = mbr::Mbr::read(&mut Cursor::new(img.clone())).unwrap();
    // Only sector 0 is written: a small buffer stands in for a huge disk.
    let mut d = Cursor::new(img);
    let g = m.grow_last(&mut d, 1 << 33, 1).unwrap();
    assert_eq!(g.last, u32::MAX as u64);
}

#[test]
fn aligned_end_never_shrinks() {
    assert_eq!(aligned_end(100, 4095, 2048), 4095);
    assert_eq!(aligned_end(100, 4000, 2048), 2047);
    assert_eq!(aligned_end(3000, 4000, 2048), 3000);
    assert_eq!(aligned_end(3000, 3000, 1), 3000);
}
