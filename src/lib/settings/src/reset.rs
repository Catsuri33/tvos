//! Resetting the box (decision 0054).
//!
//! A reset is asked for with a file on the data partition, `.reset`,
//! holding the level. init reads it at the next boot, right after mounting
//! the partition and before any service starts, so nothing has the files
//! open while they go.

use matte_ipc::ResetLevel;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The request's file name, in the data directory.
pub const REQUEST: &str = ".reset";

/// What Reset settings removes, relative to the data directory: every
/// `settings.toml*` file (the settings, their lock, a bad copy kept aside)
/// and these folders. Installed apps (`appd`, `apps`), their data and
/// what they gave Home stay.
pub const SETTINGS_DIRS: [&str; 3] = ["iwd", "wireguard", "bluetooth"];

/// Asks for a reset at the next boot. Written atomically and synced: the
/// box restarts right after.
pub fn request(data: &Path, level: ResetLevel) -> std::io::Result<()> {
    let tmp = data.join(".reset.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(level.as_str().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, data.join(REQUEST))?;
    std::fs::File::open(data)?.sync_all()
}

/// The reset asked for, if one is. A request that can't be read is no
/// request: it is removed, and the box starts as it is.
pub fn pending(data: &Path) -> Option<ResetLevel> {
    let path = data.join(REQUEST);
    let text = std::fs::read_to_string(&path).ok()?;
    let level = ResetLevel::parse(&text);
    if level.is_none() {
        log::warn!("{}: {text:?} is not a reset level; ignored", path.display());
        let _ = std::fs::remove_file(&path);
    }
    level
}

/// The paths Reset settings removes from `data`, in it now.
pub fn settings_paths(data: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(data)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml"))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths.extend(
        SETTINGS_DIRS
            .iter()
            .map(|d| data.join(d))
            .filter(|p| p.symlink_metadata().is_ok()),
    );
    paths
}

/// Reset settings: removes [`settings_paths`], then the request. init
/// makes the folders again, empty, right after. A path that can't be
/// removed is logged and the rest still go.
pub fn reset_settings(data: &Path) {
    for p in settings_paths(data) {
        let r = if p.is_dir() && !p.is_symlink() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        match r {
            Ok(()) => log::info!("reset: removed {}", p.display()),
            Err(e) => log::error!("reset: can't remove {}: {e}", p.display()),
        }
    }
    let _ = std::fs::remove_file(data.join(REQUEST));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(what: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-reset-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn request_then_pending() {
        let d = temp("request");
        assert_eq!(pending(&d), None);
        request(&d, ResetLevel::Settings).unwrap();
        assert_eq!(pending(&d), Some(ResetLevel::Settings));
        request(&d, ResetLevel::All).unwrap();
        assert_eq!(pending(&d), Some(ResetLevel::All));
        assert!(!d.join(".reset.tmp").exists());
    }

    #[test]
    fn unreadable_request_is_dropped() {
        let d = temp("bad");
        std::fs::write(d.join(REQUEST), "everything").unwrap();
        assert_eq!(pending(&d), None);
        assert!(!d.join(REQUEST).exists());
    }

    #[test]
    fn reset_settings_keeps_apps() {
        let d = temp("settings");
        for f in ["settings.toml", "settings.toml.lock", "settings.toml.bad"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        for dir in [
            "iwd",
            "wireguard",
            "bluetooth/aa:bb",
            "appd/apps/x",
            "apps/x",
            "app-data/x",
        ] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        std::fs::write(d.join("iwd/home.psk"), "secret").unwrap();
        request(&d, ResetLevel::Settings).unwrap();

        reset_settings(&d);

        let mut left: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["app-data", "appd", "apps"]);
        assert!(d.join("appd/apps/x").is_dir());
    }
}
