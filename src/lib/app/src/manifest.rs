//! An app's manifest, `app.toml`, next to everything else the app ships
//! (docs/apps/manifest.md).
//!
//! ```toml
//! id = "tvos.files"
//! name = "Files"
//! version = "0.1.0"
//! exec = "tvos-files"
//! color = "#1E7A50"
//! banner = "banner.png"
//! icon = "icon.png"
//! handles = ["file"]
//! ```

use crate::uri::Pattern;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The manifest as written.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    id: String,
    name: String,
    version: String,
    exec: String,
    #[serde(default)]
    args: Vec<String>,
    color: String,
    #[serde(default)]
    mono: Option<String>,
    /// The square picture.
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    banner: Option<String>,
    /// `banner`'s old name.
    #[serde(default)]
    icon_file: Option<String>,
    #[serde(default)]
    handles: Vec<String>,
    #[serde(default)]
    provides: Vec<String>,
}

/// What an app can offer the system besides its own screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provides {
    /// Live channels and their guide, for the TV app (decision 0034).
    LiveTv,
    /// Answers to the system's search (decision 0047).
    Search,
}

impl Provides {
    pub fn name(self) -> &'static str {
        match self {
            Provides::LiveTv => "live-tv",
            Provides::Search => "search",
        }
    }
}

/// A manifest that was read and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// Unique on the system: lowercase letters, digits, dots and dashes,
    /// reverse domain style ("org.example.player").
    pub id: String,
    /// On its tile and in Settings > Apps.
    pub name: String,
    pub version: String,
    /// The program, with its arguments.
    pub exec: PathBuf,
    pub args: Vec<String>,
    /// The tile's colour, 0xRRGGBB.
    pub color: u32,
    /// Two letters on the tile, on its colour, when its banner can't be
    /// shown ("Fi").
    pub mono: String,
    /// Its banner: a 16:9 picture filling its tile (Home, All apps, the App
    /// Store), next to the manifest.
    pub banner: PathBuf,
    /// Its icon: a square picture, next to the manifest. Beside its toasts
    /// and notifications, and in Settings > Apps.
    pub icon: PathBuf,
    /// The URIs it opens.
    pub handles: Vec<Pattern>,
    /// What it offers the system: `provides = ["live-tv"]`.
    pub provides: Vec<Provides>,
    /// The folder the manifest is in.
    pub dir: PathBuf,
}

/// Read `dir/app.toml`.
pub fn load(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join("app.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(dir, &text)
}

/// Check a manifest's text; `dir` is the folder it is in.
pub fn parse(dir: &Path, text: &str) -> Result<Manifest, String> {
    let raw: Raw = toml::from_str(text).map_err(|e| e.message().to_string())?;
    if raw.id.is_empty()
        || raw.id.len() > 64
        || !raw
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
        || raw.id.starts_with(['.', '-'])
    {
        return Err(format!(
            "id `{}`: lowercase letters, digits, dots and dashes only",
            raw.id
        ));
    }
    if raw.name.trim().is_empty() {
        return Err("name is empty".into());
    }
    let color = raw
        .color
        .strip_prefix('#')
        .filter(|h| h.len() == 6)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("color `{}`: write it #RRGGBB", raw.color))?;
    // A program name alone is looked up in PATH (the system's apps, in
    // /usr/bin); anything with a slash is a path in the app's folder.
    let exec = if raw.exec.contains('/') {
        let p = Path::new(&raw.exec);
        if p.is_absolute()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!(
                "exec `{}`: a path inside the app's folder",
                raw.exec
            ));
        }
        dir.join(p)
    } else if raw.exec.is_empty() {
        return Err("exec is empty".into());
    } else {
        PathBuf::from(&raw.exec)
    };
    let file = |key: &str, f: &str| {
        if f.is_empty() || f.contains("..") || Path::new(f).is_absolute() {
            Err(format!("{key} `{f}`: a file in the app's folder"))
        } else {
            Ok(dir.join(f))
        }
    };
    let banner = match (raw.banner, raw.icon_file) {
        (Some(_), Some(_)) => return Err("banner and icon_file: give banner only".into()),
        (Some(f), None) => file("banner", &f)?,
        (None, Some(f)) => file("icon_file", &f)?,
        (None, None) => {
            return Err("banner: required, a 16:9 picture in the app's folder".into());
        }
    };
    let icon = match raw.icon {
        // Before icons, `icon` named one of the design system's ("folder").
        Some(i) if !i.contains(['.', '/']) && !i.is_empty() => {
            return Err(format!(
                "icon `{i}`: a square picture in the app's folder (\"icon.png\")"
            ));
        }
        Some(i) => file("icon", &i)?,
        None => return Err("icon: required, a square picture in the app's folder".into()),
    };
    let handles = raw
        .handles
        .iter()
        .map(|h| Pattern::parse(h))
        .collect::<Result<Vec<_>, _>>()?;
    let provides = raw
        .provides
        .iter()
        .filter_map(|p| match p.as_str() {
            "live-tv" => Some(Provides::LiveTv),
            "search" => Some(Provides::Search),
            // Made for a newer system: the rest of the app still works.
            other => {
                log::warn!(
                    "{}: provides `{other}`, which this system doesn't know",
                    raw.id
                );
                None
            }
        })
        .collect();
    let mono = raw
        .mono
        .unwrap_or_else(|| raw.name.chars().take(2).collect());
    Ok(Manifest {
        id: raw.id,
        name: raw.name,
        version: raw.version,
        exec,
        args: raw.args,
        color,
        mono,
        banner,
        icon,
        handles,
        provides,
        dir: dir.to_path_buf(),
    })
}

impl Manifest {
    /// It publishes live channels (`provides = ["live-tv"]`).
    pub fn live_tv(&self) -> bool {
        self.provides.contains(&Provides::LiveTv)
    }

    /// It answers the system's search (`provides = ["search"]`).
    pub fn search(&self) -> bool {
        self.provides.contains(&Provides::Search)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &str = r##"
id = "tvos.files"
name = "Files"
version = "0.1.0"
exec = "tvos-files"
color = "#1E7A50"
mono = "Fi"
banner = "banner.png"
icon = "icon.png"
handles = ["file"]
"##;

    #[test]
    fn a_system_app() {
        let m = parse(Path::new("/usr/share/tvos/apps/files"), FILES).unwrap();
        assert_eq!(m.id, "tvos.files");
        assert_eq!(m.exec, Path::new("tvos-files"), "looked up in PATH");
        assert_eq!(m.color, 0x1E7A50);
        assert_eq!(m.handles, vec![Pattern::parse("file").unwrap()]);
        let dir = Path::new("/usr/share/tvos/apps/files");
        assert_eq!(m.banner, dir.join("banner.png"));
        assert_eq!(m.icon, dir.join("icon.png"));
    }

    #[test]
    fn a_banner_and_an_icon_are_required() {
        let dir = Path::new("/a");
        let e = parse(dir, &FILES.replace("banner = \"banner.png\"\n", "")).unwrap_err();
        assert!(e.contains("banner"), "{e}");
        for bad in ["../x.png", "/etc/x.png", ""] {
            let text = FILES.replace("\"banner.png\"", &format!("\"{bad}\""));
            assert!(parse(dir, &text).is_err(), "{bad}");
            let text = FILES.replace("\"icon.png\"", &format!("\"{bad}\""));
            assert!(parse(dir, &text).is_err(), "icon {bad}");
        }
        let e = parse(dir, &FILES.replace("icon = \"icon.png\"\n", "")).unwrap_err();
        assert!(e.contains("icon"), "{e}");
        // A design-system icon's name, as icons were before.
        let e = parse(dir, &FILES.replace("\"icon.png\"", "\"folder\"")).unwrap_err();
        assert!(e.contains("square picture"), "{e}");
    }

    #[test]
    fn manifests_written_before_banners_still_load() {
        // `icon_file` was the banner.
        let old = r##"
id = "dev.example.player"
name = "Player"
version = "1.0.0"
exec = "bin/player"
color = "#101010"
icon = "icon.png"
icon_file = "tile.png"
"##;
        let m = parse(Path::new("/data/apps/player"), old).unwrap();
        assert_eq!(m.banner, Path::new("/data/apps/player/tile.png"));
        let both = old.replace("icon_file", "banner = \"b.png\"\nicon_file");
        assert!(parse(Path::new("/a"), &both).is_err(), "banner twice");
    }

    #[test]
    fn an_installed_app_runs_from_its_folder() {
        let text = FILES
            .replace("exec = \"tvos-files\"", "exec = \"bin/player\"")
            .replace("tvos.files", "org.example.player");
        let m = parse(Path::new("/data/apps/player"), &text).unwrap();
        assert_eq!(m.exec, Path::new("/data/apps/player/bin/player"));
        for bad in ["/usr/bin/sh", "../other/bin", "bin/../../x"] {
            let text = FILES.replace("tvos-files", bad);
            assert!(
                parse(Path::new("/data/apps/player"), &text).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn refuses_what_it_cant_use() {
        let dir = Path::new("/a");
        assert!(
            parse(dir, &FILES.replace("tvos.files", "Tvos Files")).is_err(),
            "id"
        );
        assert!(
            parse(dir, &FILES.replace("#1E7A50", "green")).is_err(),
            "colour"
        );
        assert!(
            parse(dir, &FILES.replace("[\"file\"]", "[\"\"]")).is_err(),
            "pattern"
        );
        assert!(
            parse(dir, &format!("{FILES}\nunknown = 1")).is_err(),
            "unknown key"
        );
        let m = parse(dir, &FILES.replace("mono = \"Fi\"\n", "")).unwrap();
        assert_eq!(m.mono, "Fi", "the name's first letters");
    }

    #[test]
    fn a_channel_provider() {
        let dir = Path::new("/a");
        assert!(!parse(dir, FILES).unwrap().live_tv());
        let m = parse(dir, &format!("{FILES}provides = [\"live-tv\"]\n")).unwrap();
        assert!(m.live_tv());
        // What a newer system knows: the app still loads here.
        let m = parse(
            dir,
            &format!("{FILES}provides = [\"radio\", \"live-tv\"]\n"),
        )
        .unwrap();
        assert_eq!(m.provides, [Provides::LiveTv]);
    }

    #[test]
    fn a_search_provider() {
        let dir = Path::new("/a");
        assert!(!parse(dir, FILES).unwrap().search());
        let m = parse(dir, &format!("{FILES}provides = [\"search\"]\n")).unwrap();
        assert!(m.search() && !m.live_tv());
    }
}
