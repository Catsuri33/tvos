//! The two systems, A and B: partitions 2 and 3 of the boot disk on every
//! board (decision 0054), named on the kernel command line by
//! `matte.slot=a|b`.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Slot::A => "a",
            Slot::B => "b",
        }
    }

    /// Its partition number on the boot disk.
    pub fn partition(self) -> u32 {
        match self {
            Slot::A => 2,
            Slot::B => 3,
        }
    }

    /// Its GPT partition name.
    pub fn label(self) -> &'static str {
        match self {
            Slot::A => "system_a",
            Slot::B => "system_b",
        }
    }

    pub fn parse(s: &str) -> Option<Slot> {
        match s {
            "a" | "A" => Some(Slot::A),
            "b" | "B" => Some(Slot::B),
            _ => None,
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Slot::A => "A",
            Slot::B => "B",
        })
    }
}

/// The running slot: the last `matte.slot=` of the command line (the boot
/// entry's comes after the kernel's built-in one, and wins as `root=`
/// does).
pub fn from_cmdline(cmdline: &str) -> Option<Slot> {
    cmdline
        .split_whitespace()
        .rev()
        .find_map(|w| w.strip_prefix("matte.slot="))
        .and_then(Slot::parse)
}

/// How many `matte.slot=` there are: on the PC boards the kernel's
/// built-in line names slot A and the boot entry names the slot again, so
/// one alone means the firmware started the fallback copy
/// (`EFI/BOOT/BOOTX64.EFI`) without the entry's options.
pub fn slot_words(cmdline: &str) -> usize {
    cmdline
        .split_whitespace()
        .filter(|w| w.starts_with("matte.slot="))
        .count()
}

/// The words a boot entry or a Pi's cmdline.txt adds for a slot: its root
/// and its name. `mbr_signature`: the Pi 3's disk has no partition names,
/// its root is found by `PARTUUID=<signature>-<number>`.
pub fn root_args(slot: Slot, mbr_signature: Option<u32>) -> String {
    let root = match mbr_signature {
        Some(sig) => format!("PARTUUID={sig:08x}-{:02}", slot.partition()),
        None => format!("PARTLABEL={}", slot.label()),
    };
    format!("root={root} matte.slot={}", slot.letter())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_slot_word_wins() {
        let builtin = "ro rootwait root=PARTLABEL=system_a matte.slot=a quiet";
        assert_eq!(from_cmdline(builtin), Some(Slot::A));
        assert_eq!(slot_words(builtin), 1);
        let entry = format!("{builtin} root=PARTLABEL=system_b matte.slot=b");
        assert_eq!(from_cmdline(&entry), Some(Slot::B));
        assert_eq!(slot_words(&entry), 2);
        assert_eq!(from_cmdline("root=/dev/vda ro"), None);
        assert_eq!(from_cmdline("matte.slot=c"), None);
    }

    #[test]
    fn root_words_by_table() {
        assert_eq!(
            root_args(Slot::B, None),
            "root=PARTLABEL=system_b matte.slot=b"
        );
        assert_eq!(
            root_args(Slot::A, Some(0x7476f533)),
            "root=PARTUUID=7476f533-02 matte.slot=a"
        );
        assert_eq!(Slot::A.other(), Slot::B);
        assert_eq!(Slot::B.partition(), 3);
    }
}
