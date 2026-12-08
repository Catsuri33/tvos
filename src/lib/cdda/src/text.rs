//! CD-Text: the titles and artists some CDs carry, in packs of 18 bytes
//! (Red Book, MMC-3 annex J).

use std::collections::BTreeMap;

/// What a CD says of itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CdText {
    pub album: String,
    pub artist: String,
    /// By track number: (title, artist).
    pub tracks: BTreeMap<u8, (String, String)>,
}

const PACK: usize = 18;
const TITLE: u8 = 0x80;
const PERFORMER: u8 = 0x81;
const SIZES: u8 = 0x8F;

/// CRC-16 of a pack's first 16 bytes (CCITT polynomial, stored inverted).
fn crc(b: &[u8]) -> u16 {
    !b.iter().fold(0u16, |mut c, &b| {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x1021
            } else {
                c << 1
            };
        }
        c
    })
}

impl CdText {
    /// From the packs the drive gives. Only the first language, and only in
    /// Latin-1 (what nearly every disc with one language has).
    pub fn parse(packs: &[u8]) -> Option<CdText> {
        let mut texts: BTreeMap<u8, (u8, Vec<u8>)> = BTreeMap::new();
        for p in packs.chunks_exact(PACK) {
            let stored = u16::from_be_bytes([p[16], p[17]]);
            // Some drives leave the CRC out (zero).
            if stored != 0 && stored != crc(&p[..16]) {
                continue;
            }
            let (kind, track, block) = (p[0], p[1] & 0x7F, p[3]);
            if block >> 4 & 7 != 0 {
                continue; // another language
            }
            match kind {
                // Two bytes a character: not read.
                TITLE | PERFORMER if block & 0x80 != 0 => return None,
                TITLE | PERFORMER => texts
                    .entry(kind)
                    .or_insert((track, Vec::new()))
                    .1
                    .extend_from_slice(&p[4..16]),
                // The first says the characters: 0 Latin-1, 1 ASCII.
                SIZES if track == 0 && p[4] > 1 => return None,
                _ => {}
            }
        }
        let mut out = CdText::default();
        for (kind, (first, bytes)) in texts {
            // One text a track, 0 being the album's, each ended by a NUL.
            let mut last = String::new();
            for (n, raw) in bytes.split(|b| *b == 0).enumerate() {
                let Some(track) = u8::try_from(n).ok().and_then(|n| first.checked_add(n)) else {
                    break;
                };
                if track > 99 {
                    break;
                }
                // A tab: the same as the one before.
                let text = if raw == b"\t" {
                    last.clone()
                } else {
                    let s: String = raw.iter().map(|b| *b as char).collect();
                    s.trim().to_string()
                };
                last = text.clone();
                if text.is_empty() {
                    continue;
                }
                match (kind, track) {
                    (TITLE, 0) => out.album = text,
                    (PERFORMER, 0) => out.artist = text,
                    (TITLE, t) => out.tracks.entry(t).or_default().0 = text,
                    (_, t) => out.tracks.entry(t).or_default().1 = text,
                }
            }
        }
        (out != CdText::default()).then_some(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The packs of `texts` (NUL-separated, from the album's on).
    fn packs(kind: u8, texts: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, part) in texts.chunks(12).enumerate() {
            let track = texts[..i * 12].iter().filter(|b| **b == 0).count() as u8;
            let mut p = vec![kind, track, i as u8, 0];
            p.extend_from_slice(part);
            p.resize(16, 0);
            p.extend(crc(&p).to_be_bytes());
            out.extend(p);
        }
        out
    }

    #[test]
    fn titles_and_artists_of_the_album_and_its_tracks() {
        let mut p = packs(TITLE, b"Copper Coast\0Harbour Lights\0\xC9t\xE9\0");
        p.extend(packs(PERFORMER, b"Mara Quist\0\t\0Someone Else\0"));
        let t = CdText::parse(&p).unwrap();
        assert_eq!(t.album, "Copper Coast");
        assert_eq!(t.artist, "Mara Quist");
        assert_eq!(
            t.tracks[&1],
            ("Harbour Lights".to_string(), "Mara Quist".to_string())
        );
        assert_eq!(
            t.tracks[&2],
            ("Été".to_string(), "Someone Else".to_string())
        );
    }

    #[test]
    fn damaged_and_odd_packs_are_left_out() {
        let mut p = packs(TITLE, b"Album\0One\0");
        p[5] ^= 0xFF;
        assert_eq!(CdText::parse(&p), None, "its CRC is wrong");
        assert_eq!(CdText::parse(&[]), None);
        assert_eq!(CdText::parse(&[0x80; 17]), None);
        let mut p = packs(TITLE, b"Album\0One\0");
        p[3] |= 0x80;
        let c = crc(&p[..16]).to_be_bytes();
        p[16..18].copy_from_slice(&c);
        assert_eq!(CdText::parse(&p), None, "two bytes a character");
    }
}
