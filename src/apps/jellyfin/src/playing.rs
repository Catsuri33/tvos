//! What the player is told about a title of the server, besides where it
//! is: its About (story, year, genres, who made it, poster) and its
//! chapters (decision 0026). Fetched when it is chosen; without them (an
//! old server, no network for a moment) it plays all the same.

use crate::api::{Api, Details, Item, Kind};
use std::path::{Path, PathBuf};
use tvos_app::{Chapter, PlayAbout};

/// The poster the player shows, 2:3, at twice its size on the stage.
const POSTER: (u32, u32) = (416, 624);
/// Actors named in the About panel, in the server's order.
const STARRING: usize = 3;

/// Where the poster of what plays is kept: one at a time.
pub fn dir(data: &Path) -> PathBuf {
    data.join("playing")
}

/// The item's details and its poster in `dir` (on a worker thread). The
/// poster is best effort: without it, About shows the rest.
pub fn fetch(
    api: &Api,
    item: &Item,
    dir: &Path,
) -> Result<(Details, Option<PathBuf>), tvos_http::Error> {
    let details = api.details(&item.id)?;
    let poster = if item.has_poster() {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(format!("{}.jpg", item.id));
        // The last title's poster goes.
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                if e.path() != path {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        if path.exists() {
            Some(path)
        } else {
            match api.poster(&item.id, POSTER.0, POSTER.1).and_then(|b| {
                std::fs::write(&path, b).map_err(|e| tvos_http::Error::Network(e.to_string()))
            }) {
                Ok(()) => Some(path),
                Err(e) => {
                    log::info!("jellyfin: no poster for the player: {e}");
                    None
                }
            }
        }
    } else {
        None
    };
    Ok((details, poster))
}

/// The About panel's content.
pub fn about(item: &Item, d: &Details, poster: Option<&Path>) -> PlayAbout {
    let names = |kind: &str, max: usize| -> Option<String> {
        let v: Vec<&str> = d
            .people
            .iter()
            .filter(|p| p.kind == kind && !p.name.is_empty())
            .map(|p| p.name.as_str())
            .take(max)
            .collect();
        (!v.is_empty()).then(|| v.join(", "))
    };
    let mut credits = Vec::new();
    if let Some(n) = names("Director", 2) {
        credits.push(("Director".to_string(), n));
    }
    if let Some(n) = names("Actor", STARRING) {
        credits.push(("Starring".to_string(), n));
    }
    PlayAbout {
        // An episode: its own name, its show's is the player's title.
        title: if item.kind == Kind::Episode {
            item.name.clone()
        } else {
            String::new()
        },
        year: item.production_year,
        runtime_min: item
            .runtime_ms()
            .map(|ms| (ms / 60_000) as u32)
            .filter(|m| *m > 0),
        score: d.community_rating.filter(|r| *r > 0.0),
        rating: item.official_rating.clone().filter(|r| !r.is_empty()),
        genres: d.genres.clone(),
        overview: item.overview.clone(),
        credits,
        poster: poster.map(|p| p.to_string_lossy().into_owned()),
    }
}

/// The chapters, in order. One chapter alone isn't worth a button.
pub fn chapters(d: &Details) -> Vec<Chapter> {
    let mut v: Vec<Chapter> = d
        .chapters
        .iter()
        .map(|c| Chapter {
            title: c.name.trim().to_string(),
            start_ms: c.start_ms(),
        })
        .collect();
    v.sort_by_key(|c| c.start_ms);
    v.dedup_by_key(|c| c.start_ms);
    if v.len() < 2 {
        v.clear();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_and_chapters_from_the_server() {
        let item: Item = serde_json::from_str(
            r#"{"Id":"0123456789abcdef0123456789abcdef","Name":"Big Buck Bunny","Type":"Movie","Overview":"A rabbit.",
                "ProductionYear":2008,"RunTimeTicks":6000000000,"OfficialRating":null}"#,
        )
        .unwrap();
        let d: Details = serde_json::from_str(
            r#"{"Genres":["Animation","Short"],"CommunityRating":6.8,
                "People":[{"Name":"Sacha Goedegebure","Type":"Director"},{"Name":"A","Type":"Actor"},{"Name":"W","Type":"Writer"}],
                "Chapters":[{"Name":"Intro","StartPositionTicks":150000000},{"Name":"Previously on","StartPositionTicks":0}]}"#,
        )
        .unwrap();
        let a = about(&item, &d, Some(Path::new("/data/p.jpg")));
        assert_eq!(a.title, "", "a film's name is the player's title");
        assert_eq!(
            (a.year, a.runtime_min, a.score, a.rating.as_deref()),
            (Some(2008), Some(10), Some(6.8), None)
        );
        assert_eq!(
            a.credits,
            [
                ("Director".to_string(), "Sacha Goedegebure".to_string()),
                ("Starring".to_string(), "A".to_string())
            ]
        );
        assert_eq!(a.poster.as_deref(), Some("/data/p.jpg"));
        let c = chapters(&d);
        assert_eq!(
            c.iter()
                .map(|c| (c.title.as_str(), c.start_ms))
                .collect::<Vec<_>>(),
            [("Previously on", 0), ("Intro", 15_000)]
        );
        let one: Details = serde_json::from_str(
            r#"{"Chapters":[{"Name":"Chapter 1","StartPositionTicks":0}],"People":null}"#,
        )
        .unwrap();
        assert!(chapters(&one).is_empty(), "one chapter: no button");
    }
}
