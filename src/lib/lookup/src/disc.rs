//! An audio CD, by the places of its tracks: its names and its cover. What
//! is sent is the disc's id, made from them.

use crate::{get, plain_id, prune, write, COVERS, MAX_ANSWER, MAX_COVER, MUSICBRAINZ};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use matte_cdda::Toc;

/// CDs kept; the oldest go.
const KEPT: usize = 200;

/// What was found of a CD.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub release: String,
    pub album: String,
    pub artist: String,
    pub date: String,
    #[serde(default)]
    pub label: String,
    /// By track number from 1: title and artists.
    pub tracks: Vec<(String, Vec<String>)>,
    /// The cover's file.
    #[serde(default)]
    pub cover: Option<PathBuf>,
}

/// The id MusicBrainz knows a disc by (musicbrainz.org/doc/Disc_ID_Calculation):
/// SHA-1 of its tracks' places, in a base 64 of its own.
pub fn disc_id(toc: &Toc) -> String {
    use base64::Engine;
    // Places count from the start of the disc, 150 sectors before its
    // first.
    let (first, last) = match (toc.tracks.first(), toc.tracks.last()) {
        (Some(f), Some(l)) => (f.number, l.number),
        _ => (0, 0),
    };
    let mut s = format!("{first:02X}{last:02X}{:08X}", toc.end + 150);
    for n in 1..=99 {
        let at = toc.track(n).map_or(0, |t| t.start + 150);
        s.push_str(&format!("{at:08X}"));
    }
    let sha = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, s.as_bytes());
    base64::engine::general_purpose::STANDARD
        .encode(sha)
        .replace('+', ".")
        .replace('/', "_")
        .replace('=', "-")
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Release {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    label_info: Vec<LabelInfo>,
    #[serde(default)]
    media: Vec<Medium>,
    #[serde(default)]
    cover_art_archive: Option<Covers>,
}

#[derive(Deserialize)]
struct Covers {
    #[serde(default)]
    front: bool,
}

#[derive(Deserialize)]
struct Credit {
    name: String,
    #[serde(default)]
    joinphrase: String,
}

#[derive(Deserialize)]
struct LabelInfo {
    label: Option<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Medium {
    #[serde(default)]
    discs: Vec<Id>,
    #[serde(default)]
    tracks: Vec<MbTrack>,
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbTrack {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist_credit: Vec<Credit>,
}

/// MusicBrainz's answer for disc `id`: the release (one with a cover if
/// there is a choice, else the first) and whether it has a cover.
fn parse(json: &[u8], id: &str) -> Result<Option<(Found, bool)>, String> {
    let a: Answer = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let front = |r: &Release| r.cover_art_archive.as_ref().is_some_and(|c| c.front);
    let medium = |r: &Release| {
        r.media
            .iter()
            .position(|m| m.discs.iter().any(|d| d.id == id))
    };
    let Some((r, m)) = a
        .releases
        .iter()
        .filter_map(|r| Some((r, medium(r)?)))
        // The first of the best: min_by_key keeps the order.
        .min_by_key(|(r, _)| !front(r))
    else {
        return Ok(None);
    };
    let words = |c: &[Credit]| {
        c.iter()
            .map(|c| format!("{}{}", c.name, c.joinphrase))
            .collect::<String>()
    };
    let found = Found {
        release: r.id.clone(),
        album: r.title.clone(),
        artist: words(&r.artist_credit),
        date: r.date.clone().unwrap_or_default(),
        label: r
            .label_info
            .iter()
            .find_map(|l| l.label.as_ref())
            .map(|l| l.name.clone())
            .unwrap_or_default(),
        tracks: r.media[m]
            .tracks
            .iter()
            .map(|t| {
                (
                    t.title.clone(),
                    t.artist_credit.iter().map(|c| c.name.clone()).collect(),
                )
            })
            .collect(),
        cover: None,
    };
    Ok(Some((found, front(r))))
}

/// The servers asked, whether they may be, and where answers are kept.
pub struct Lookup<'a> {
    musicbrainz: &'a str,
    covers: &'a str,
    allowed: &'a dyn Fn() -> bool,
    dir: PathBuf,
}

impl<'a> Lookup<'a> {
    /// Answers are kept in `dir`. `allowed`: the viewer's setting now.
    pub fn new(dir: &Path, allowed: &'a dyn Fn() -> bool) -> Self {
        Self {
            musicbrainz: MUSICBRAINZ,
            covers: COVERS,
            allowed,
            dir: dir.join("cd"),
        }
    }

    /// What was found of the CD before, without asking anyone.
    pub fn kept(&self, toc: &Toc) -> Option<Found> {
        let json = std::fs::read(self.dir.join(format!("{}.json", disc_id(toc)))).ok()?;
        let mut f: Found = serde_json::from_slice(&json).ok()?;
        f.cover = f.cover.filter(|c| c.is_file());
        Some(f)
    }

    /// Ask what the CD is. Slow: not on the UI thread.
    pub fn ask(&self, toc: &Toc) -> Result<Option<Found>, String> {
        let id = disc_id(toc);
        let url = format!(
            "{}/ws/2/discid/{id}?fmt=json&cdstubs=no&inc=artist-credits+recordings+labels",
            self.musicbrainz
        );
        let Some(json) = get(&url, MAX_ANSWER, self.allowed)? else {
            return Ok(None);
        };
        let Some((mut found, front)) = parse(&json, &id)? else {
            return Ok(None);
        };
        if front && plain_id(&found.release) {
            let url = format!("{}/release/{}/front-500", self.covers, found.release);
            match get(&url, MAX_COVER, self.allowed) {
                Ok(None) => {}
                Ok(Some(bytes)) => {
                    let path = self.dir.join(format!("{id}.img"));
                    match write(&path, &bytes) {
                        Ok(()) => found.cover = Some(path),
                        Err(e) => log::warn!("{}: {e}", path.display()),
                    }
                }
                // Its names are worth having without it.
                Err(e) => log::info!("no cover: {e}"),
            }
        }
        let path = self.dir.join(format!("{id}.json"));
        let json = serde_json::to_vec(&found).map_err(|e| e.to_string())?;
        if let Err(e) = write(&path, &json) {
            log::warn!("{}: {e}", path.display());
        }
        prune(&self.dir, KEPT);
        Ok(Some(found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::dir;
    use crate::USER_AGENT;

    /// The disc of MusicBrainz's own documentation.
    fn toc() -> Toc {
        let starts = [150, 15363, 32314, 46592, 63414, 80489];
        let entries: Vec<_> = starts
            .iter()
            .enumerate()
            .map(|(i, s)| (i as u8 + 1, s - 150, true))
            .collect();
        Toc::from_entries(&entries, 95462 - 150)
    }

    const ID: &str = "49HHV7Eb8UKF3aQiNmu1GR8vKTY-";

    #[test]
    fn the_disc_id_is_musicbrainzs() {
        assert_eq!(disc_id(&toc()), ID);
    }

    fn answer() -> String {
        let track = |t: &str| {
            format!(
                r#"{{"title":"{t}","artist-credit":[{{"name":"Mara","joinphrase":" & "}},{{"name":"Jon"}}]}}"#
            )
        };
        let release = |id: &str, title: &str, front: bool| {
            format!(
                r#"{{"id":"{id}","title":"{title}","date":"2001-02-03",
                "artist-credit":[{{"name":"Mara","joinphrase":" & "}},{{"name":"Jon"}}],
                "label-info":[{{"label":null}},{{"label":{{"name":"Tideline"}}}}],
                "cover-art-archive":{{"front":{front}}},
                "media":[{{"discs":[{{"id":"other"}}],"tracks":[{}]}},{{"discs":[{{"id":"{ID}"}}],"tracks":[{},{}]}}]}}"#,
                track("Wrong disc"),
                track("One"),
                track("Two")
            )
        };
        format!(
            r#"{{"id":"{ID}","releases":[{},{}]}}"#,
            release("aa-1", "No cover", false),
            release("bb-2", "Copper Coast", true)
        )
    }

    #[test]
    fn the_release_with_a_cover_and_this_disc_of_it() {
        let (f, front) = parse(answer().as_bytes(), ID).unwrap().unwrap();
        assert!(front);
        assert_eq!(
            (f.release.as_str(), f.album.as_str()),
            ("bb-2", "Copper Coast")
        );
        assert_eq!(
            (f.artist.as_str(), f.label.as_str()),
            ("Mara & Jon", "Tideline")
        );
        assert_eq!(f.tracks.len(), 2);
        assert_eq!(
            f.tracks[1],
            ("Two".into(), vec!["Mara".into(), "Jon".into()])
        );
        assert_eq!(parse(br#"{"releases":[]}"#, ID).unwrap(), None);
        assert!(parse(b"<html>", ID).is_err());
    }

    /// A server for both, and the requests it got.
    fn serve() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        crate::testing::serve(|head| {
            Some(if head.contains("/discid/") {
                answer().into_bytes()
            } else {
                b"a picture".to_vec()
            })
        })
    }

    #[test]
    fn nothing_is_asked_while_the_setting_is_off() {
        let (url, seen) = serve();
        let d = dir("cd-off");
        let off = || false;
        let l = Lookup {
            musicbrainz: &url,
            covers: &url,
            ..Lookup::new(&d, &off)
        };
        assert!(l.ask(&toc()).is_err());
        assert_eq!(l.kept(&toc()), None);
        assert!(seen.lock().unwrap().is_empty());

        // Turned off between the names and the cover: no second request.
        let asked = std::cell::Cell::new(0);
        let once = || asked.replace(asked.get() + 1) == 0;
        let l = Lookup {
            allowed: &once,
            ..l
        };
        let f = l.ask(&toc()).unwrap().unwrap();
        assert_eq!((f.album.as_str(), f.cover), ("Copper Coast", None));
        assert_eq!(seen.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_answer_is_kept_and_says_only_which_disc() {
        let (url, seen) = serve();
        let d = dir("cd-on");
        let on = || true;
        let l = Lookup {
            musicbrainz: &url,
            covers: &url,
            ..Lookup::new(&d, &on)
        };
        let f = l.ask(&toc()).unwrap().unwrap();
        assert_eq!(
            std::fs::read(f.cover.as_ref().unwrap()).unwrap(),
            b"a picture"
        );
        assert_eq!(l.kept(&toc()), Some(f));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with(&format!("GET /ws/2/discid/{ID}?")));
        assert!(seen[1].starts_with("GET /release/bb-2/front-500 "));
        assert!(seen[0].contains(USER_AGENT), "{}", seen[0]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
