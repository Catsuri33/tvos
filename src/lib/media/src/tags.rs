//! Music tags: what a file says it is, from the names each format uses
//! (FFmpeg brings ID3, MP4 and Vorbis comments close to one another, not all
//! the way) to one [`MusicTags`]. Nothing is lost: a tag without a field of
//! its own is kept in `other` under its own name.

use matte_ipc::MusicTags;

/// A tag longer than this is cut: a file can carry anything.
const MAX_VALUE: usize = 2_000;
/// Lyrics are longer.
const MAX_LYRICS: usize = 20_000;
/// Tags kept in `other`.
const MAX_OTHER: usize = 64;
/// Names kept in a list (artists, genres).
const MAX_LIST: usize = 16;

/// `s` without control characters (line breaks stay) and at most `max`
/// bytes long.
fn clean(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        let c = match c {
            '\r' => continue,
            '\n' | '\t' => c,
            c if c.is_control() => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > max {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// Several values in one tag: FFmpeg joins repeated Vorbis comments with
/// ";", ID3v2.4 separates with NUL (";" from FFmpeg too). "/" and "," are
/// in names (AC/DC): never cut there.
fn list(into: &mut Vec<String>, value: &str) {
    for v in value.split(';') {
        let v = clean(v, MAX_VALUE);
        if !v.is_empty() && into.len() < MAX_LIST && !into.contains(&v) {
            into.push(v);
        }
    }
}

/// "3", "3/12", "03 / 12".
fn number(value: &str) -> (Option<u32>, Option<u32>) {
    let mut parts = value.splitn(2, '/');
    let mut n = || {
        parts
            .next()
            .and_then(|p| p.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
    };
    (n(), n())
}

/// One [`MusicTags`] from a file's tags, in their order: the first value of
/// a field wins.
pub fn parse<K: AsRef<str>, V: AsRef<str>>(raw: &[(K, V)]) -> MusicTags {
    let mut t = MusicTags::default();
    let set = |field: &mut String, v: &str, max: usize| {
        if field.is_empty() {
            *field = clean(v, max);
        }
    };
    for (key, value) in raw {
        let (key, value) = (key.as_ref(), value.as_ref());
        if value.trim().is_empty() {
            continue;
        }
        // "ALBUM ARTIST", "album_artist" and "AlbumArtist" are one.
        let name: String = key
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-'))
            .flat_map(char::to_lowercase)
            .collect();
        match name.as_str() {
            "title" => set(&mut t.title, value, MAX_VALUE),
            // "artists": one name a value, better than "artist" in words.
            "artist" if t.artists.is_empty() => list(&mut t.artists, value),
            "artists" => {
                t.artists.clear();
                list(&mut t.artists, value)
            }
            "artist" => {}
            "album" => set(&mut t.album, value, MAX_VALUE),
            "albumartist" => set(&mut t.album_artist, value, MAX_VALUE),
            "track" | "tracknumber" => {
                let (n, of) = number(value);
                t.track = t.track.or(n);
                t.track_total = t.track_total.or(of);
            }
            "tracktotal" | "totaltracks" => t.track_total = t.track_total.or(number(value).0),
            "disc" | "discnumber" => {
                let (n, of) = number(value);
                t.disc = t.disc.or(n);
                t.disc_total = t.disc_total.or(of);
            }
            "disctotal" | "totaldiscs" => t.disc_total = t.disc_total.or(number(value).0),
            "date" | "year" => set(&mut t.date, value, MAX_VALUE),
            "genre" => list(&mut t.genres, value),
            "composer" => set(&mut t.composer, value, MAX_VALUE),
            "label" | "publisher" | "organization" => set(&mut t.label, value, MAX_VALUE),
            "isrc" | "tsrc" => set(&mut t.isrc, value, MAX_VALUE),
            "comment" | "description" => set(&mut t.comment, value, MAX_VALUE),
            "replaygaintrackgain" => set(&mut t.track_gain, value, MAX_VALUE),
            "replaygainalbumgain" => set(&mut t.album_gain, value, MAX_VALUE),
            // ID3's carry their language: "lyrics-eng".
            n if n.starts_with("lyrics") || n == "unsyncedlyrics" => {
                set(&mut t.lyrics, value, MAX_LYRICS)
            }
            // How the file was made, not what the music is.
            "majorbrand" | "minorversion" | "compatiblebrands" | "handlername" | "vendorid"
            | "language" => {}
            _ => {
                let kv = (clean(key, 100), clean(value, MAX_VALUE));
                if t.other.len() < MAX_OTHER && !t.other.contains(&kv) {
                    t.other.push(kv);
                }
            }
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_formats_names_come_to_one() {
        let id3 = parse(&[
            ("title", "Time"),
            ("artist", "Pink Floyd"),
            ("album_artist", "Pink Floyd"),
            ("album", "The Dark Side of the Moon"),
            ("track", "4/10"),
            ("disc", "1/1"),
            ("date", "1973-03-01"),
            ("lyrics-eng", "Ticking away\r\nthe moments"),
            ("TBPM", "120"),
        ]);
        assert_eq!((id3.track, id3.track_total), (Some(4), Some(10)));
        assert_eq!(id3.year(), Some("1973"));
        assert_eq!(id3.lyrics, "Ticking away\nthe moments");
        assert_eq!(id3.other, [("TBPM".to_string(), "120".to_string())]);

        let vorbis = parse(&[
            ("TITLE", "Time"),
            ("ARTIST", "Simon;Garfunkel"),
            ("ALBUM ARTIST", "Both"),
            ("TRACKNUMBER", "04"),
            ("TRACKTOTAL", "10"),
            ("GENRE", "Folk;Rock;Folk"),
            ("REPLAYGAIN_TRACK_GAIN", "-7.42 dB"),
        ]);
        assert_eq!(vorbis.artists, ["Simon", "Garfunkel"]);
        assert_eq!(vorbis.album_artist, "Both");
        assert_eq!((vorbis.track, vorbis.track_total), (Some(4), Some(10)));
        assert_eq!(vorbis.genres, ["Folk", "Rock"]);
        assert_eq!(vorbis.track_gain, "-7.42 dB");
    }

    #[test]
    fn names_with_slashes_stay_whole() {
        let t = parse(&[("artist", "AC/DC"), ("genre", "R&B, Soul")]);
        assert_eq!(t.artists, ["AC/DC"]);
        assert_eq!(t.genres, ["R&B, Soul"]);
    }

    #[test]
    fn odd_values_are_bounded() {
        let long = "é".repeat(5_000);
        let mut raw = vec![("comment".to_string(), long)];
        raw.extend((0..500).map(|i| (format!("X{i}"), "v\u{0}\u{7}".to_string())));
        raw.push(("track".into(), "A1".into()));
        raw.push(("date".into(), "été 73".into()));
        let t = parse(&raw);
        assert!(t.comment.len() <= MAX_VALUE + '…'.len_utf8());
        assert_eq!(t.other.len(), MAX_OTHER);
        assert_eq!(t.other[0].1, "v");
        assert_eq!(t.track, None);
        assert_eq!(t.year(), None);
    }
}
