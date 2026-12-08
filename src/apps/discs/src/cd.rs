//! An audio CD (decision 0061): its tracks, what they are called, and the
//! music handed to the system player.

use std::path::Path;
use matte_app::{MusicItem, MusicTags};
use matte_cdda::{CdText, Location, Toc, Track};
use matte_lookup::disc::Found;

#[derive(Debug, Clone, PartialEq)]
pub struct Cd {
    pub toc: Toc,
    /// What the disc itself says.
    pub text: CdText,
    /// What MusicBrainz says.
    pub found: Option<Found>,
    /// It is being asked.
    pub asking: bool,
}

impl Cd {
    /// Read the disc in `device`. Slow: not on the UI thread.
    pub fn read(device: &Path) -> Result<Cd, String> {
        let drive = matte_cdda::Drive::open(device).map_err(|e| e.to_string())?;
        Ok(Cd {
            toc: drive.toc().map_err(|e| e.to_string())?,
            text: drive.text().unwrap_or_default(),
            found: None,
            asking: false,
        })
    }

    /// The disc's own word wins, then MusicBrainz's.
    pub fn album(&self) -> Option<&str> {
        let found = self.found.as_ref().map(|f| f.album.as_str());
        [Some(self.text.album.as_str()), found]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
    }

    pub fn artist(&self) -> Option<&str> {
        let found = self.found.as_ref().map(|f| f.artist.as_str());
        [Some(self.text.artist.as_str()), found]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
    }

    /// Someone named its tracks.
    pub fn named(&self) -> bool {
        self.found.is_some() || self.text.tracks.values().any(|t| !t.0.is_empty())
    }

    pub fn tags(&self, t: &Track) -> MusicTags {
        let own = self.text.tracks.get(&t.number);
        let found = self
            .found
            .as_ref()
            .and_then(|f| f.tracks.get(usize::from(t.number).checked_sub(1)?));
        let title = own
            .map(|o| o.0.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| found.map(|f| f.0.clone()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| format!("Track {}", t.number));
        let artists = own
            .map(|o| o.1.clone())
            .filter(|s| !s.is_empty())
            .map(|a| vec![a])
            .or_else(|| found.map(|f| f.1.clone()).filter(|a| !a.is_empty()))
            .or_else(|| self.artist().map(|a| vec![a.to_string()]))
            .unwrap_or_default();
        let f = self.found.as_ref();
        MusicTags {
            title,
            artists,
            album: self.album().unwrap_or("Audio CD").into(),
            album_artist: self.artist().unwrap_or_default().into(),
            track: Some(t.number.into()),
            track_total: Some(self.toc.tracks.len() as u32),
            date: f.map(|f| f.date.clone()).unwrap_or_default(),
            label: f.map(|f| f.label.clone()).unwrap_or_default(),
            ..Default::default()
        }
    }

    /// The whole disc, for the player.
    pub fn items(&self, device: &Path) -> Vec<MusicItem> {
        let cover = self
            .found
            .as_ref()
            .and_then(|f| f.cover.as_ref())
            .map(|c| c.to_string_lossy().into_owned());
        self.toc
            .tracks
            .iter()
            .map(|t| MusicItem {
                url: Location {
                    device: device.into(),
                    track: t.number,
                }
                .uri(),
                tags: self.tags(t),
                cover: cover.clone(),
                duration_ms: t.duration_ms(),
                ..Default::default()
            })
            .collect()
    }

    /// Three tracks, without reading a disc: for screenshots and tests.
    pub fn demo() -> Cd {
        let mut text = CdText {
            album: "Copper Coast".into(),
            artist: "Mara Quist".into(),
            ..Default::default()
        };
        for (n, t) in ["Harbour Lights", "Salt and Wire", "Undertow"]
            .into_iter()
            .enumerate()
        {
            text.tracks.insert(n as u8 + 1, (t.into(), String::new()));
        }
        Cd {
            toc: Toc::from_entries(
                &[(1, 0, true), (2, 16_050, true), (3, 30_075, true)],
                49_275,
            ),
            text,
            found: None,
            asking: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_discs_words_win_and_musicbrainz_fills_in() {
        let mut cd = Cd::demo();
        cd.text.tracks.remove(&3);
        cd.found = Some(Found {
            album: "Other name".into(),
            date: "2001".into(),
            tracks: vec![
                ("a".into(), vec![]),
                ("b".into(), vec!["Jon".into()]),
                ("Undertow (live)".into(), vec!["Mara".into(), "Jon".into()]),
            ],
            cover: Some("/data/cd/x.img".into()),
            ..Default::default()
        });
        let items = cd.items(Path::new("/dev/sr0"));
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].url, "cdda:///dev/sr0?track=1");
        assert_eq!(items[0].tags.title, "Harbour Lights");
        assert_eq!(items[0].tags.artists, ["Mara Quist"]);
        assert_eq!(items[1].tags.artists, ["Jon"]);
        assert_eq!(items[2].tags.title, "Undertow (live)");
        assert_eq!(items[2].tags.album, "Copper Coast");
        assert_eq!(items[2].tags.date, "2001");
        assert_eq!(items[0].cover.as_deref(), Some("/data/cd/x.img"));
    }

    #[test]
    fn a_disc_nobody_named_still_plays() {
        let cd = Cd {
            text: CdText::default(),
            ..Cd::demo()
        };
        assert!(!cd.named());
        let t = cd.tags(&cd.toc.tracks[1]);
        assert_eq!(
            (t.title.as_str(), t.album.as_str()),
            ("Track 2", "Audio CD")
        );
        assert!(t.artists.is_empty());
    }
}
