//! One piece of music: what its file doesn't say of it, its cover, and its
//! lyrics. Found by what is known: its ISRC, or its title and artist (the
//! file's name when there are no tags: "Artist - Title.mp3").

use crate::{get, plain_id, prune, write, COVERS, LYRICS, MAX_ANSWER, MAX_COVER, MUSICBRAINZ};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use matte_ipc::MusicTags;

/// Pieces kept; the oldest go.
const KEPT: usize = 2000;
/// Nothing found is asked again after this long.
const ASK_AGAIN: Duration = Duration::from_secs(7 * 24 * 3600);
/// The same piece is as long, give or take this.
const SAME_LENGTH_MS: u64 = 5_000;

/// Albums of one name asked for a cover.
const MAX_GROUPS: usize = 3;

/// What to look for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Piece {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub isrc: String,
    /// 0: unknown.
    pub duration_ms: u64,
}

impl Piece {
    /// From its tags, its file's name for what they leave out. None: too
    /// little is known to find it and not another.
    pub fn of(tags: &MusicTags, file: Option<&Path>, duration_ms: u64) -> Option<Piece> {
        let (a, t) = file
            .and_then(|f| f.file_stem()?.to_str())
            .map(from_name)
            .unwrap_or_default();
        let or = |s: &str, d: String| if s.is_empty() { d } else { s.to_string() };
        let p = Piece {
            title: or(&tags.title, t),
            artist: or(
                tags.artists
                    .first()
                    .map_or(tags.album_artist.as_str(), |a| a),
                a,
            ),
            album: tags.album.clone(),
            isrc: tags
                .isrc
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect(),
            duration_ms,
        };
        (!p.title.is_empty() && !p.artist.is_empty()).then_some(p)
    }

    /// The name its answers are kept under.
    fn key(&self, kind: &str) -> String {
        let s = format!(
            "{kind}\n{}\n{}\n{}\n{}\n{}",
            loose(&self.title),
            loose(&self.artist),
            loose(&self.album),
            self.isrc,
            self.duration_ms / 1000
        );
        let sha = ring::digest::digest(&ring::digest::SHA256, s.as_bytes());
        sha.as_ref()[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// (artist, title) of a file named "Artist - Title", "03 Artist - Title",
/// "Artist - Album - 03 - Title"; else the title alone.
fn from_name(stem: &str) -> (String, String) {
    let parts: Vec<&str> = stem.split(" - ").map(str::trim).collect();
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // A track number in front isn't the artist's.
    let bare = |s: &str| -> String {
        let t = s.trim_start_matches(|c: char| c.is_ascii_digit());
        let n = s.len() - t.len();
        let rest = t.trim_start_matches(['.', ' ', '_', '-']);
        if (1..=3).contains(&n) && rest.len() < t.len() && !rest.is_empty() {
            rest.to_string()
        } else {
            s.to_string()
        }
    };
    let after_number = parts
        .iter()
        .position(|p| number(p))
        .filter(|i| *i > 0)
        .and_then(|i| parts.get(i + 1));
    let names: Vec<&str> = parts.iter().copied().filter(|p| !number(p)).collect();
    match (names.as_slice(), after_number) {
        ([], _) => Default::default(),
        ([one], _) => (String::new(), bare(one)),
        ([artist, ..], Some(title)) => (bare(artist), title.to_string()),
        ([artist, title, ..], None) => (bare(artist), title.to_string()),
    }
}

/// `s` as names are compared: letters and digits, in lower case.
fn loose(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// One is the other, or starts it ("Time", "Time (2011 remaster)").
fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (loose(a), loose(b));
    !a.is_empty() && !b.is_empty() && (a.starts_with(&b) || b.starts_with(&a))
}

/// `title` says it is a version of the piece that `wanted` doesn't name: its
/// instrumental, a remix, a concert. (A remaster is the same piece.)
fn another_version(title: &str, wanted: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .map(str::to_lowercase)
            .collect()
    };
    let wanted = words(wanted);
    words(title).iter().any(|w| {
        [
            "instrumental",
            "remix",
            "mix",
            "live",
            "karaoke",
            "acoustic",
            "acapella",
            "cappella",
            "demo",
            "cover",
        ]
        .contains(&w.as_str())
            && !wanted.contains(w)
    })
}

fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// `s` as one phrase of a MusicBrainz search.
fn phrase(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What was found of a piece.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub tags: MusicTags,
    #[serde(default)]
    pub cover: Option<PathBuf>,
    /// The cover was looked for (it isn't when the file has one).
    #[serde(default)]
    cover_asked: bool,
    #[serde(default)]
    release: String,
    /// The album, and others of its name the piece is on (the same one is
    /// often there twice): any of them may have the cover.
    #[serde(default)]
    groups: Vec<String>,
}

/// The recording of `json` (a search's answer) that is `p`, if one is.
fn parse(json: &[u8], p: &Piece) -> Result<Option<Found>, String> {
    use serde_json::Value;
    let v: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let list = |v: &Value, k: &str| v[k].as_array().cloned().unwrap_or_default();
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let same = |r: &Value| {
        let long = r["length"].as_u64().unwrap_or(0);
        let length =
            long == 0 || p.duration_ms == 0 || long.abs_diff(p.duration_ms) <= SAME_LENGTH_MS;
        let artist = list(r, "artist-credit").iter().any(|c| {
            alike(&text(c, "name"), &p.artist) || alike(&text(&c["artist"], "name"), &p.artist)
        });
        length && artist && alike(&text(r, "title"), &p.title)
    };
    let recordings: Vec<Value> = list(&v, "recordings").into_iter().filter(same).collect();
    let Some(first) = recordings.first().cloned() else {
        return Ok(None);
    };
    // The same piece is there many times (remasters, bootlegs). Of all the
    // albums they are on: the one the file names, else an official album
    // rather than a compilation, the first that came out.
    let on: Vec<(Value, Value)> = recordings
        .into_iter()
        .flat_map(|r| {
            list(&r, "releases")
                .into_iter()
                .map(move |x| (r.clone(), x))
        })
        .collect();
    let (r, release) = on
        .iter()
        .min_by_key(|(r, x)| {
            let g = &x["release-group"];
            let date = text(x, "date");
            (
                another_version(&text(r, "title"), &p.title),
                p.album.is_empty() || !alike(&text(x, "title"), &p.album),
                x["status"].as_str() != Some("Official"),
                !list(g, "secondary-types").is_empty(),
                g["primary-type"].as_str() != Some("Album"),
                if date.is_empty() { "9999".into() } else { date },
            )
        })
        .cloned()
        .unwrap_or((first, Value::Null));
    let release = Some(release);
    // Another album than the file's: its track number, date and cover
    // aren't this one's.
    let release = release
        .filter(|x| p.album.is_empty() || alike(&text(x, "title"), &p.album))
        .unwrap_or_default();
    let mut groups = vec![text(&release["release-group"], "id")];
    for (_, x) in &on {
        let g = text(&x["release-group"], "id");
        if loose(&text(x, "title")) == loose(&text(&release, "title")) && !groups.contains(&g) {
            groups.push(g);
        }
    }
    groups.truncate(MAX_GROUPS);
    let medium = list(&release, "media")
        .into_iter()
        .next()
        .unwrap_or_default();
    let track = list(&medium, "track")
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut raw: Vec<(&str, String)> = vec![
        ("title", text(&r, "title")),
        (
            "artists",
            list(&r, "artist-credit")
                .iter()
                .map(|c| text(c, "name"))
                .collect::<Vec<_>>()
                .join(";"),
        ),
        ("album", text(&release, "title")),
        ("date", text(&release, "date")),
        ("track", text(&track, "number")),
        (
            "tracktotal",
            medium["track-count"]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_default(),
        ),
        (
            "albumartist",
            list(&release, "artist-credit")
                .iter()
                .map(|c| text(c, "name"))
                .collect::<Vec<_>>()
                .join(", "),
        ),
    ];
    for t in list(&r, "tags").iter().take(3) {
        raw.push(("genre", text(t, "name")));
    }
    Ok(Some(Found {
        // Cleaned and bounded as a file's are.
        tags: matte_media::tags::parse(&raw),
        release: text(&release, "id"),
        groups,
        ..Default::default()
    }))
}

/// Something is missing that a search can give.
pub fn lacks_info(t: &MusicTags) -> bool {
    t.title.is_empty() || t.artists.is_empty() || t.album.is_empty()
}

/// The servers asked, and where answers are kept.
pub struct Lookup {
    musicbrainz: String,
    covers: String,
    lyrics: String,
    dir: PathBuf,
}

impl Lookup {
    pub fn new(dir: &Path) -> Self {
        Self {
            musicbrainz: MUSICBRAINZ.into(),
            covers: COVERS.into(),
            lyrics: LYRICS.into(),
            dir: dir.to_path_buf(),
        }
    }

    /// An answer kept: `Some(None)`, nothing was found lately.
    fn kept<T: for<'a> Deserialize<'a>>(&self, path: &Path) -> Option<Option<T>> {
        let v: Option<T> = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let old = || {
            std::fs::metadata(path)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|e| e > ASK_AGAIN))
        };
        if v.is_none() && old() {
            return None;
        }
        Some(v)
    }

    fn keep<T: Serialize>(&self, path: &Path, v: &Option<T>) {
        let r = serde_json::to_vec(v)
            .map_err(std::io::Error::other)
            .and_then(|j| write(path, &j));
        if let Err(e) = r {
            log::warn!("{}: {e}", path.display());
        }
        prune(&self.dir, KEPT);
    }

    /// What `p` is, and its cover if one is wanted. Slow.
    pub fn info(
        &self,
        p: &Piece,
        want_cover: bool,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Option<Found>, String> {
        let path = self.dir.join(p.key("info") + ".json");
        let (mut found, fresh) = match self.kept::<Found>(&path) {
            Some(f) => (f, false),
            None => {
                let query = if p.isrc.len() == 12 {
                    format!("isrc:{}", p.isrc)
                } else {
                    // Both are needed; the rest only puts the likely ones
                    // first.
                    let mut q = format!(
                        "+recording:{} +artist:{} status:official primarytype:album",
                        phrase(&p.title),
                        phrase(&p.artist)
                    );
                    if !p.album.is_empty() {
                        q.push_str(&format!(" release:{}", phrase(&p.album)));
                    }
                    if p.duration_ms > SAME_LENGTH_MS {
                        q.push_str(&format!(
                            " dur:[{} TO {}]",
                            p.duration_ms - SAME_LENGTH_MS,
                            p.duration_ms + SAME_LENGTH_MS
                        ));
                    }
                    q
                };
                let url = format!(
                    "{}/ws/2/recording?fmt=json&limit=100&query={}",
                    self.musicbrainz,
                    escape(&query)
                );
                let found = match get(&url, MAX_ANSWER, allowed)? {
                    Some(json) => parse(&json, p)?,
                    None => None,
                };
                (found, true)
            }
        };
        let mut changed = fresh;
        if let Some(f) = &mut found {
            f.cover = f.cover.take().filter(|c| c.is_file());
            if want_cover && f.cover.is_none() && !f.cover_asked {
                match self.cover(f, &path, allowed) {
                    Ok(c) => {
                        f.cover = c;
                        f.cover_asked = true;
                        changed = true;
                    }
                    // Its names are worth having without it; asked again
                    // next time.
                    Err(e) => log::info!("no cover: {e}"),
                }
            }
        }
        if changed {
            self.keep(&path, &found);
        }
        Ok(found)
    }

    /// The front of its album, or of another edition of it.
    fn cover(
        &self,
        f: &Found,
        answer: &Path,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Option<PathBuf>, String> {
        let groups = f.groups.iter().map(|g| ("release-group", g));
        for (kind, id) in std::iter::once(("release", &f.release)).chain(groups) {
            if !plain_id(id) {
                continue;
            }
            let url = format!("{}/{kind}/{id}/front-500", self.covers);
            if let Some(bytes) = get(&url, MAX_COVER, allowed)? {
                let path = answer.with_extension("img");
                write(&path, &bytes).map_err(|e| e.to_string())?;
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    /// Its lyrics, with their times if they are known so. Slow.
    pub fn lyrics(&self, p: &Piece, allowed: &dyn Fn() -> bool) -> Result<Option<String>, String> {
        let path = self.dir.join(p.key("lyrics") + ".json");
        if let Some(kept) = self.kept::<String>(&path) {
            return Ok(kept);
        }
        let mut url = format!(
            "{}/api/get?artist_name={}&track_name={}",
            self.lyrics,
            escape(&p.artist),
            escape(&p.title)
        );
        if !p.album.is_empty() {
            url.push_str(&format!("&album_name={}", escape(&p.album)));
        }
        let secs = (p.duration_ms + 500) / 1000;
        if (1..=3600).contains(&secs) {
            url.push_str(&format!("&duration={secs}"));
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            #[serde(default)]
            synced_lyrics: Option<String>,
            #[serde(default)]
            plain_lyrics: Option<String>,
        }
        let found = match get(&url, MAX_ANSWER, allowed)? {
            Some(json) => {
                let a: Answer = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
                [a.synced_lyrics, a.plain_lyrics]
                    .into_iter()
                    .flatten()
                    // Cleaned and bounded as a file's are.
                    .map(|l| matte_media::tags::parse(&[("lyrics", l)]).lyrics)
                    .find(|l| !l.is_empty())
            }
            None => None,
        };
        self.keep(&path, &found);
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{dir, serve};

    fn lookup(url: &str, dir: &Path) -> Lookup {
        Lookup {
            musicbrainz: url.into(),
            covers: url.into(),
            lyrics: url.into(),
            dir: dir.into(),
        }
    }

    fn piece() -> Piece {
        Piece {
            title: "Time".into(),
            artist: "Pink Floyd".into(),
            duration_ms: 413_000,
            ..Default::default()
        }
    }

    const ANSWER: &str = r#"{"recordings":[
      {"title":"Time","length":200000,"artist-credit":[{"name":"Pink Floyd"}]},
      {"title":"Time","length":413500,"artist-credit":[{"name":"Someone Else"}]},
      {"title":"Time","length":413000,"artist-credit":[{"name":"Pink Floyd"}],
       "releases":[{"id":"cc-3","title":"Lille 1988","status":"Bootleg","date":"1988","release-group":{"id":"c9","primary-type":"Album"}}]},
      {"title":"Time (remastered)","length":412000,"artist-credit":[{"name":"Pink Floyd"}],
       "tags":[{"name":"rock"}],
       "releases":[
        {"id":"aa-1","title":"Best Of","status":"Official","date":"1960","release-group":{"id":"a9","primary-type":"Album","secondary-types":["Compilation"]}},
        {"id":"bb-2","title":"The Dark Side of the Moon","status":"Official","date":"1973-03-01",
         "artist-credit":[{"name":"Pink Floyd"}],
         "release-group":{"id":"b9","primary-type":"Album"},
         "media":[{"track-count":10,"track":[{"number":"4"}]}]}]}]}"#;

    #[test]
    fn names_of_files() {
        let f = |s: &str| from_name(s);
        let is = |a: &str, t: &str| (a.to_string(), t.to_string());
        assert_eq!(f("Pink Floyd - Time"), is("Pink Floyd", "Time"));
        assert_eq!(f("04. Pink Floyd - Time"), is("Pink Floyd", "Time"));
        assert_eq!(f("04 - Pink Floyd - Time"), is("Pink Floyd", "Time"));
        assert_eq!(
            f("Pink Floyd - The Dark Side - 04 - Time"),
            is("Pink Floyd", "Time")
        );
        assert_eq!(f("04 Time"), is("", "Time"));
        assert_eq!(f("99 - 99"), is("", ""));
        assert_eq!(f("2Pac - Changes"), is("2Pac", "Changes"));
    }

    #[test]
    fn too_little_is_not_asked() {
        let t = MusicTags {
            title: "Time".into(),
            ..Default::default()
        };
        assert_eq!(Piece::of(&t, None, 0), None);
        assert_eq!(
            Piece::of(&MusicTags::default(), Some(Path::new("/m/A - B.mp3")), 0)
                .map(|p| (p.artist, p.title)),
            Some(("A".into(), "B".into()))
        );
    }

    #[test]
    fn the_right_recording_and_its_own_album() {
        let f = parse(ANSWER.as_bytes(), &piece()).unwrap().unwrap();
        assert_eq!(f.tags.album, "The Dark Side of the Moon");
        assert_eq!((f.tags.track, f.tags.track_total), (Some(4), Some(10)));
        assert_eq!(f.tags.genres, ["rock"]);
        assert_eq!(f.release, "bb-2");
        // The file says another album: nothing of this one is its.
        let other = Piece {
            album: "Live".into(),
            ..piece()
        };
        let f = parse(ANSWER.as_bytes(), &other).unwrap().unwrap();
        assert_eq!((f.tags.album.as_str(), f.release.as_str()), ("", ""));
        let long = Piece {
            duration_ms: 900_000,
            ..piece()
        };
        assert_eq!(parse(ANSWER.as_bytes(), &long).unwrap(), None);
        assert!(parse(b"<html>", &piece()).is_err());
    }

    #[test]
    fn the_piece_itself_and_every_edition_of_its_album() {
        let json = r#"{"recordings":[
          {"title":"Time (instrumental)","length":413000,"artist-credit":[{"name":"Pink Floyd"}],
           "releases":[{"id":"aa","title":"Time","status":"Official","date":"1970","release-group":{"id":"a1","primary-type":"Album"}}]},
          {"title":"Time","length":413000,"artist-credit":[{"name":"Pink Floyd"}],
           "releases":[{"id":"bb","title":"Time","status":"Official","date":"1973","release-group":{"id":"b1","primary-type":"Single"}},
                       {"id":"cc","title":"Time","status":"Official","date":"1974","release-group":{"id":"c1","primary-type":"Single"}},
                       {"id":"dd","title":"Hits","status":"Official","date":"1980","release-group":{"id":"d1","primary-type":"Single"}}]}]}"#;
        let f = parse(json.as_bytes(), &piece()).unwrap().unwrap();
        assert_eq!((f.tags.title.as_str(), f.release.as_str()), ("Time", "bb"));
        assert_eq!(f.groups, ["b1", "a1", "c1"]);
    }

    #[test]
    fn nothing_is_asked_while_its_setting_is_off() {
        let (url, seen) = serve(|_| Some(ANSWER.into()));
        let d = dir("off");
        let l = lookup(&url, &d);
        assert!(l.info(&piece(), true, &|| false).is_err());
        assert!(l.lyrics(&piece(), &|| false).is_err());
        assert!(seen.lock().unwrap().is_empty());
        // Nor kept as not found.
        assert!(!d.exists());
    }

    #[test]
    fn a_piece_is_asked_once() {
        let (url, seen) = serve(|head| {
            if head.contains("/ws/2/recording") {
                Some(ANSWER.into())
            } else if head.contains("/release-group/b9/") {
                Some(b"a picture".to_vec())
            } else if head.contains("/api/get") {
                Some(br#"{"instrumental":false,"plainLyrics":"Ticking","syncedLyrics":"[00:01.00] Ticking"}"#.to_vec())
            } else {
                None
            }
        });
        let d = dir("once");
        let l = lookup(&url, &d);
        let on = || true;
        let f = l.info(&piece(), true, &on).unwrap().unwrap();
        // The release has no cover, its group has.
        let cover = f.cover.clone().unwrap();
        assert_eq!(std::fs::read(cover).unwrap(), b"a picture");
        assert_eq!(
            l.lyrics(&piece(), &on).unwrap().as_deref(),
            Some("[00:01.00] Ticking")
        );
        assert_eq!(seen.lock().unwrap().len(), 4);
        // Kept: the setting may be off by now.
        assert_eq!(l.info(&piece(), true, &|| false).unwrap(), Some(f));
        assert!(l.lyrics(&piece(), &|| false).unwrap().is_some());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert!(
            seen[0].contains("query=%2Brecording%3A%22Time%22%20%2Bartist%3A%22Pink%20Floyd%22%20"),
            "{}",
            seen[0]
        );
        assert!(
            seen[3]
                .starts_with("GET /api/get?artist_name=Pink%20Floyd&track_name=Time&duration=413 "),
            "{}",
            seen[3]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn lyrics_that_are_not_there_are_not_asked_again_at_once() {
        let (url, seen) = serve(|_| None);
        let d = dir("none");
        let l = lookup(&url, &d);
        for _ in 0..3 {
            assert_eq!(l.lyrics(&piece(), &|| true).unwrap(), None);
        }
        assert_eq!(seen.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The real services, for their answers' shape: run by hand.
    #[test]
    #[ignore = "asks musicbrainz.org, coverartarchive.org and lrclib.net"]
    fn the_real_services_answer() {
        let d = dir("real");
        let l = Lookup::new(&d);
        let f = l.info(&piece(), true, &|| true).unwrap().unwrap();
        println!("{f:?}");
        assert!(!f.tags.album.is_empty() && f.cover.is_some());
        let words = l.lyrics(&piece(), &|| true).unwrap();
        println!("{:?}", words.as_deref().map(str::len));
        assert!(!matte_media::lyrics::parse(&words.unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
