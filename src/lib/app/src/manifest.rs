//! An app's manifest, `app.toml`, next to everything else the app ships
//! (docs/apps/manifest.md).
//!
//! ```toml
//! id = "tvos.files"
//! name = "Files"
//! version = "0.1.0"
//! exec = "tvos-files"
//! color = "#1E7A50"
//! mono = "Fi"
//! icon = "folder"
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
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    icon_file: Option<String>,
    #[serde(default)]
    handles: Vec<String>,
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
    /// Two letters on the tile when it has no icon ("Fi").
    pub mono: String,
    /// One of the design system's icons, by name ("folder").
    pub icon: Option<String>,
    /// A picture for the tile, next to the manifest (PNG).
    pub icon_file: Option<PathBuf>,
    /// The URIs it opens.
    pub handles: Vec<Pattern>,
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
    let icon_file = match raw.icon_file {
        Some(f) if f.contains("..") || Path::new(&f).is_absolute() => {
            return Err(format!("icon_file `{f}`: a file in the app's folder"));
        }
        Some(f) => Some(dir.join(f)),
        None => None,
    };
    let handles = raw
        .handles
        .iter()
        .map(|h| Pattern::parse(h))
        .collect::<Result<Vec<_>, _>>()?;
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
        icon: raw.icon,
        icon_file,
        handles,
        dir: dir.to_path_buf(),
    })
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
icon = "folder"
handles = ["file"]
"##;

    #[test]
    fn a_system_app() {
        let m = parse(Path::new("/usr/share/tvos/apps/files"), FILES).unwrap();
        assert_eq!(m.id, "tvos.files");
        assert_eq!(m.exec, Path::new("tvos-files"), "looked up in PATH");
        assert_eq!(m.color, 0x1E7A50);
        assert_eq!(m.handles, vec![Pattern::parse("file").unwrap()]);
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
}
