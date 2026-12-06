//! Installing and removing an app of the catalogue (decision 0028).
//!
//! The package is downloaded whole, checked against catalog.toml's size
//! and SHA-256, unpacked into a hidden folder next to where it goes,
//! checked again (its manifest must be the catalogue's app, at its
//! version, with its program inside the folder), then moved into place
//! with one rename. Anything that fails leaves the apps' folder as it was.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tvos_policy::CatalogApp;

/// The most a package may unpack to: a bound on what a small, valid
/// archive can claim to hold.
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No answer, or not the file: what the network said.
    Network(String),
    /// The download isn't what catalog.toml names.
    Mismatch(String),
    /// The archive isn't a package of this app.
    Package(String),
    /// The data partition refused.
    Disk(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Network(e) => write!(f, "couldn't download it ({e})"),
            Error::Mismatch(e) => write!(f, "the download isn't the one the catalogue names ({e})"),
            Error::Package(e) => write!(f, "the package isn't valid ({e})"),
            Error::Disk(e) => write!(f, "couldn't write it ({e})"),
        }
    }
}

fn disk(e: std::io::Error) -> Error {
    Error::Disk(e.to_string())
}

/// Download `app`'s package: exactly its size, at most.
pub fn download(app: &CatalogApp) -> Result<Vec<u8>, Error> {
    let client = tvos_http::Client::new(Duration::from_secs(10), Duration::from_secs(600));
    let bytes = client
        .get(&app.url, &Vec::new(), app.size)
        .map_err(|e| match e {
            tvos_http::Error::TooLarge => {
                Error::Mismatch(format!("larger than {} bytes", app.size))
            }
            e => Error::Network(e.to_string()),
        })?;
    verify(app, &bytes)?;
    Ok(bytes)
}

/// The package is the one catalog.toml names.
pub fn verify(app: &CatalogApp, bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() as u64 != app.size {
        return Err(Error::Mismatch(format!(
            "{} bytes instead of {}",
            bytes.len(),
            app.size
        )));
    }
    let sum = sha256(bytes);
    if sum != app.sha256 {
        return Err(Error::Mismatch(format!("SHA-256 {sum}")));
    }
    Ok(())
}

pub fn sha256(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Install `app` from its verified package into `apps_dir`, replacing a
/// version already there (`current`, its folder). Returns where it is.
pub fn install(
    app: &CatalogApp,
    package: &[u8],
    apps_dir: &Path,
    current: Option<&Path>,
) -> Result<PathBuf, Error> {
    if let Some(c) = current {
        inside(c, apps_dir)?;
    }
    fs::create_dir_all(apps_dir).map_err(disk)?;
    let target = current
        .map(Path::to_path_buf)
        .unwrap_or_else(|| apps_dir.join(&app.id));
    let staging = apps_dir.join(format!(".{}.new", app.id));
    let old = apps_dir.join(format!(".{}.old", app.id));
    for leftover in [&staging, &old] {
        if leftover.exists() {
            fs::remove_dir_all(leftover).map_err(disk)?;
        }
    }
    fs::create_dir(&staging).map_err(disk)?;
    if let Err(e) = unpack(package, &staging).and_then(|()| check(app, &staging)) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    if target.exists() {
        fs::rename(&target, &old).map_err(disk)?;
    }
    if let Err(e) = fs::rename(&staging, &target) {
        // Put the version that was there back.
        if old.exists() {
            let _ = fs::rename(&old, &target);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(disk(e));
    }
    if old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(target)
}

/// Remove the installed app in `dir` (inside `apps_dir`), and what it kept
/// in `data` (its data folder and its channels on Home): an app removed
/// leaves no session or token behind.
pub fn remove(id: &str, dir: &Path, apps_dir: &Path, data: &Path) -> Result<(), Error> {
    inside(dir, apps_dir)?;
    fs::remove_dir_all(dir).map_err(disk)?;
    let app_data = data.join("app-data").join(id);
    if app_data.exists() {
        fs::remove_dir_all(&app_data).map_err(disk)?;
    }
    let _ = fs::remove_file(data.join("content").join(format!("{id}.json")));
    Ok(())
}

/// `dir` is a folder right inside `apps_dir`: the Catalogue never touches
/// anything else (a system app, or a path a manifest made up).
fn inside(dir: &Path, apps_dir: &Path) -> Result<(), Error> {
    let ok = dir.parent() == Some(apps_dir)
        && dir
            .file_name()
            .is_some_and(|n| !n.to_string_lossy().starts_with('.'));
    if ok {
        Ok(())
    } else {
        Err(Error::Disk(format!(
            "{} isn't an installed app's folder",
            dir.display()
        )))
    }
}

/// Unpack a tar.gz into `dir`: folders and regular files only, each below
/// `dir`; files are 0644, or 0755 when executable in the archive.
fn unpack(package: &[u8], dir: &Path) -> Result<(), Error> {
    let bad = |e: std::io::Error| Error::Package(e.to_string());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(package));
    let mut total: u64 = 0;
    for entry in archive.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?.into_owned();
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(Error::Package(format!(
                "{} is outside the package",
                path.display()
            )));
        }
        let to = dir.join(&path);
        match entry.header().entry_type() {
            tar::EntryType::Directory => fs::create_dir_all(&to).map_err(disk)?,
            tar::EntryType::Regular => {
                total += entry.header().size().map_err(bad)?;
                if total > MAX_UNPACKED {
                    return Err(Error::Package("it unpacks to more than 1 GiB".into()));
                }
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent).map_err(disk)?;
                }
                let exec = entry.header().mode().map_err(bad)? & 0o111 != 0;
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(if exec { 0o755 } else { 0o644 })
                    .open(&to)
                    .map_err(disk)?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = entry.read(&mut buf).map_err(bad)?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).map_err(disk)?;
                }
                out.sync_all().map_err(disk)?;
            }
            other => {
                return Err(Error::Package(format!(
                    "{} is a {other:?}, not a file or a folder",
                    path.display()
                )))
            }
        }
    }
    Ok(())
}

/// What was unpacked is `app`: its manifest's id and version, a program
/// inside the folder.
fn check(app: &CatalogApp, dir: &Path) -> Result<(), Error> {
    let m = tvos_app::manifest::load(dir).map_err(Error::Package)?;
    if m.id != app.id {
        return Err(Error::Package(format!("it is {}, not {}", m.id, app.id)));
    }
    if m.version != app.version {
        return Err(Error::Package(format!(
            "it is version {}, not {}",
            m.version, app.version
        )));
    }
    if !m.exec.starts_with(dir) || !m.exec.is_file() {
        return Err(Error::Package(format!(
            "its program {} isn't in the package",
            m.exec.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tvos-catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A package of `files` (path, mode, contents), as tools/package.sh
    /// makes them.
    fn package(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, mode, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(*mode);
            h.set_entry_type(tar::EntryType::Regular);
            b.append_data(&mut h, path, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn manifest(id: &str, version: &str) -> String {
        format!("id = \"{id}\"\nname = \"Movies\"\nversion = \"{version}\"\nexec = \"bin/movies\"\ncolor = \"#336699\"\n")
    }

    fn entry(id: &str, version: &str, bytes: &[u8]) -> CatalogApp {
        CatalogApp {
            id: id.into(),
            name: "Movies".into(),
            summary: String::new(),
            description: String::new(),
            publisher: String::new(),
            homepage: String::new(),
            license: String::new(),
            version: version.into(),
            url: "https://example.com/movies.tar.gz".into(),
            sha256: sha256(bytes),
            size: bytes.len() as u64,
            color: "#336699".into(),
            mono: "Mo".into(),
            icon: None,
        }
    }

    #[test]
    fn installs_updates_and_removes() {
        let root = tmp("install");
        let (apps, data) = (root.join("apps"), root.join("data"));
        let v1 = package(&[
            (
                "app.toml",
                0o644,
                manifest("org.example.movies", "1.0.0").as_bytes(),
            ),
            ("bin/movies", 0o755, b"#!/bin/sh\n"),
        ]);
        let app = entry("org.example.movies", "1.0.0", &v1);
        verify(&app, &v1).unwrap();
        let dir = install(&app, &v1, &apps, None).unwrap();
        assert_eq!(dir, apps.join("org.example.movies"));
        let mode = |p: &Path| {
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(p).unwrap().permissions())
                & 0o7777
        };
        assert_eq!(mode(&dir.join("bin/movies")), 0o755);
        assert_eq!(mode(&dir.join("app.toml")), 0o644);

        // An update replaces the folder, wherever it is.
        let v2 = package(&[
            (
                "app.toml",
                0o644,
                manifest("org.example.movies", "1.1.0").as_bytes(),
            ),
            ("bin/movies", 0o755, b"v2"),
        ]);
        let app2 = entry("org.example.movies", "1.1.0", &v2);
        assert_eq!(install(&app2, &v2, &apps, Some(&dir)).unwrap(), dir);
        assert_eq!(fs::read(dir.join("bin/movies")).unwrap(), b"v2");
        assert_eq!(
            fs::read_dir(&apps).unwrap().count(),
            1,
            "no staging or old folder left"
        );

        fs::create_dir_all(data.join("app-data/org.example.movies")).unwrap();
        fs::create_dir_all(data.join("content")).unwrap();
        fs::write(data.join("content/org.example.movies.json"), "{}").unwrap();
        remove("org.example.movies", &dir, &apps, &data).unwrap();
        assert!(!dir.exists() && !data.join("app-data/org.example.movies").exists());
        assert!(!data.join("content/org.example.movies.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_what_the_catalogue_doesnt_name() {
        let root = tmp("refuse");
        let apps = root.join("apps");
        let good = package(&[
            (
                "app.toml",
                0o644,
                manifest("org.example.movies", "1.0.0").as_bytes(),
            ),
            ("bin/movies", 0o755, b"x"),
        ]);
        let app = entry("org.example.movies", "1.0.0", &good);
        let mut tampered = good.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(
            matches!(verify(&app, &tampered), Err(Error::Mismatch(_))),
            "another SHA-256"
        );
        assert!(
            matches!(verify(&app, &good[1..]), Err(Error::Mismatch(_))),
            "another size"
        );

        let refused = |files: &[(&str, u32, &[u8])], id: &str, version: &str| {
            let p = package(files);
            let r = install(&entry(id, version, &p), &p, &apps, None);
            assert!(matches!(r, Err(Error::Package(_))), "{r:?}");
            assert_eq!(
                fs::read_dir(&apps).unwrap().count(),
                0,
                "nothing left behind"
            );
        };
        let m = manifest("org.example.movies", "1.0.0");
        refused(
            &[
                ("app.toml", 0o644, m.as_bytes()),
                ("bin/movies", 0o755, b"x"),
            ],
            "org.example.other",
            "1.0.0",
        );
        refused(
            &[
                ("app.toml", 0o644, m.as_bytes()),
                ("bin/movies", 0o755, b"x"),
            ],
            "org.example.movies",
            "2.0.0",
        );
        refused(
            &[("app.toml", 0o644, m.as_bytes())],
            "org.example.movies",
            "1.0.0",
        );
        let outside = manifest("org.example.movies", "1.0.0").replace("bin/movies", "/usr/bin/sh");
        refused(
            &[("app.toml", 0o644, outside.as_bytes())],
            "org.example.movies",
            "1.0.0",
        );

        // A link in the archive.
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "app.toml", "/etc/passwd").unwrap();
        let p = b.into_inner().unwrap().finish().unwrap();
        assert!(matches!(
            install(&entry("org.example.movies", "1.0.0", &p), &p, &apps, None),
            Err(Error::Package(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn touches_only_installed_apps_folders() {
        let apps = Path::new("/data/apps");
        assert!(inside(Path::new("/data/apps/tvos.jellyfin"), apps).is_ok());
        assert!(inside(Path::new("/usr/share/tvos/apps/files"), apps).is_err());
        assert!(inside(Path::new("/data/apps"), apps).is_err());
        assert!(inside(Path::new("/data/apps/.x.new"), apps).is_err());
        assert!(inside(Path::new("/data/apps/a/b"), apps).is_err());
    }
}
