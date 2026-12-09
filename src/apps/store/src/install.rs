//! Installing and removing an app (decision 0029).
//!
//! The package is downloaded whole, checked against the size and SHA-256
//! its release's matte-package.toml gives, unpacked into a hidden
//! folder next to where it goes, checked again (its manifest, its program
//! inside the folder), then moved into place with one rename. Anything
//! that fails leaves the apps' folder as it was.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use matte_app::manifest::Manifest;

/// The most a package may unpack to: a bound on what a small, valid
/// archive can claim to hold.
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No answer, or not the file: what the network said.
    Network(String),
    /// The download isn't the one announced.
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
            Error::Mismatch(e) => write!(f, "the download isn't the one announced ({e})"),
            Error::Package(e) => write!(f, "{e}"),
            Error::Disk(e) => write!(f, "couldn't write it ({e})"),
        }
    }
}

fn disk(e: std::io::Error) -> Error {
    Error::Disk(e.to_string())
}

/// A package to install, as it was announced.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    /// The id and version its app.toml must have (`None`: any).
    pub id: Option<String>,
    pub version: Option<String>,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// What was installed.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
}

/// Download `p`: exactly its size, at most, telling `progress` the bytes
/// received as they come.
pub fn download(p: &Package, progress: impl FnMut(u64)) -> Result<Vec<u8>, Error> {
    let client = matte_http::Client::new(Duration::from_secs(10), Duration::from_secs(600));
    let bytes = client
        .get_progress(&p.url, &Vec::new(), p.size, progress)
        .map_err(|e| match e {
            matte_http::Error::TooLarge => Error::Mismatch(format!("larger than {} bytes", p.size)),
            e => Error::Network(e.to_string()),
        })?;
    verify(p, &bytes)?;
    Ok(bytes)
}

/// The download is the one announced.
pub fn verify(p: &Package, bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() as u64 != p.size {
        return Err(Error::Mismatch(format!(
            "{} bytes instead of {}",
            bytes.len(),
            p.size
        )));
    }
    let sum = sha256(bytes);
    if sum != p.sha256 {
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

/// Install the verified `package` into `apps_dir`, in the folder named
/// after its id, replacing a version there (`current`: its folder, if it
/// is elsewhere in `apps_dir`). `accept` sees the unpacked manifest and may
/// refuse it (an id that isn't this one's to take).
pub fn install(
    p: &Package,
    package: &[u8],
    apps_dir: &Path,
    current: Option<&Path>,
    accept: impl FnOnce(&Manifest) -> Result<(), String>,
) -> Result<Installed, Error> {
    if let Some(c) = current {
        inside(c, apps_dir)?;
    }
    fs::create_dir_all(apps_dir).map_err(disk)?;
    let tag = std::process::id();
    let staging = apps_dir.join(format!(".install-{tag}.new"));
    let old = apps_dir.join(format!(".install-{tag}.old"));
    for leftover in [&staging, &old] {
        if leftover.exists() {
            fs::remove_dir_all(leftover).map_err(disk)?;
        }
    }
    fs::create_dir(&staging).map_err(disk)?;
    let checked = unpack(package, &staging)
        .and_then(|()| check(p, &staging))
        .and_then(|m| accept(&m).map(|()| m).map_err(Error::Package));
    let m = match checked {
        Ok(m) => m,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    let target = current
        .map(Path::to_path_buf)
        .unwrap_or_else(|| apps_dir.join(&m.id));
    // The manifest's id can't hold '/' or start with '.', but a package
    // from GitHub is untrusted: check where it lands all the same.
    if let Err(e) = inside(&target, apps_dir) {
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
    Ok(Installed {
        id: m.id,
        name: m.name,
        version: m.version,
        dir: target,
    })
}

/// Remove the installed app in `dir` (inside `apps_dir`), and what it kept
/// in `data` (its data folder with its local storage, its cache and its
/// channels on Home): an app removed leaves no session or token behind.
pub fn remove(id: &str, dir: &Path, apps_dir: &Path, data: &Path) -> Result<(), Error> {
    inside(dir, apps_dir)?;
    fs::remove_dir_all(dir).map_err(disk)?;
    let app_data = data.join("app-data").join(id);
    if app_data.exists() {
        fs::remove_dir_all(&app_data).map_err(disk)?;
    }
    let cache = matte_storage::cache_dir(data, id);
    if cache.exists() {
        fs::remove_dir_all(&cache).map_err(disk)?;
    }
    let _ = fs::remove_file(data.join("content").join(format!("{id}.json")));
    Ok(())
}

/// `dir` is a folder right inside `apps_dir`: the store never touches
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
    let bad = |e: std::io::Error| Error::Package(format!("the package isn't valid ({e})"));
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
                "the package isn't valid ({} is outside it)",
                path.display()
            )));
        }
        let to = dir.join(&path);
        match entry.header().entry_type() {
            tar::EntryType::Directory => fs::create_dir_all(&to).map_err(disk)?,
            tar::EntryType::Regular => {
                total += entry.header().size().map_err(bad)?;
                if total > MAX_UNPACKED {
                    return Err(Error::Package(
                        "the package unpacks to more than 1 GiB".into(),
                    ));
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
                    "the package isn't valid ({} is a {other:?}, not a file or a folder)",
                    path.display()
                )))
            }
        }
    }
    Ok(())
}

/// What was unpacked is an app: a manifest (the announced id and version,
/// when there are), a program inside the folder.
fn check(p: &Package, dir: &Path) -> Result<Manifest, Error> {
    let m = matte_app::manifest::load(dir)
        .map_err(|e| Error::Package(format!("it isn't a Matte app ({e})")))?;
    if let Some(id) = p.id.as_deref().filter(|id| *id != m.id) {
        return Err(Error::Package(format!("it is {}, not {id}", m.id)));
    }
    if let Some(v) = p.version.as_deref().filter(|v| *v != m.version) {
        return Err(Error::Package(format!(
            "it is version {}, not {v}",
            m.version
        )));
    }
    if !m.exec.starts_with(dir) || !m.exec.is_file() {
        return Err(Error::Package(format!(
            "its program {} isn't in the package",
            m.exec.display()
        )));
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-catalog-{name}-{}", std::process::id()));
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
        format!("id = \"{id}\"\nname = \"Movies\"\nversion = \"{version}\"\nexec = \"bin/movies\"\ncolor = \"#336699\"\nbanner = \"banner.png\"\nicon = \"icon.png\"\n")
    }

    fn announced(id: Option<&str>, version: Option<&str>, bytes: &[u8]) -> Package {
        Package {
            id: id.map(String::from),
            version: version.map(String::from),
            url: "https://example.com/movies.tar.gz".into(),
            sha256: sha256(bytes),
            size: bytes.len() as u64,
        }
    }

    fn any(_: &Manifest) -> Result<(), String> {
        Ok(())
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
        let p = announced(Some("org.example.movies"), Some("1.0.0"), &v1);
        verify(&p, &v1).unwrap();
        let done = install(&p, &v1, &apps, None, any).unwrap();
        assert_eq!(done.dir, apps.join("org.example.movies"));
        assert_eq!(
            (done.name.as_str(), done.version.as_str()),
            ("Movies", "1.0.0")
        );
        let mode = |p: &Path| {
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(p).unwrap().permissions())
                & 0o7777
        };
        assert_eq!(mode(&done.dir.join("bin/movies")), 0o755);
        assert_eq!(mode(&done.dir.join("app.toml")), 0o644);

        // An update replaces the folder; from GitHub, nothing is announced
        // but the hash, and the manifest says what it is.
        let v2 = package(&[
            (
                "app.toml",
                0o644,
                manifest("org.example.movies", "1.1.0").as_bytes(),
            ),
            ("bin/movies", 0o755, b"v2"),
        ]);
        let p2 = announced(None, None, &v2);
        let done2 = install(&p2, &v2, &apps, Some(&done.dir), any).unwrap();
        assert_eq!(
            (done2.dir.as_path(), done2.version.as_str()),
            (done.dir.as_path(), "1.1.0")
        );
        assert_eq!(fs::read(done.dir.join("bin/movies")).unwrap(), b"v2");
        assert_eq!(
            fs::read_dir(&apps).unwrap().count(),
            1,
            "no staging or old folder left"
        );

        fs::create_dir_all(data.join("app-data/org.example.movies/local-storage")).unwrap();
        fs::create_dir_all(data.join("app-cache/org.example.movies")).unwrap();
        fs::write(data.join("app-cache/org.example.movies/poster"), "jpeg").unwrap();
        fs::create_dir_all(data.join("content")).unwrap();
        fs::write(data.join("content/org.example.movies.json"), "{}").unwrap();
        remove("org.example.movies", &done.dir, &apps, &data).unwrap();
        assert!(!done.dir.exists() && !data.join("app-data/org.example.movies").exists());
        assert!(
            !data.join("app-cache/org.example.movies").exists(),
            "its cache too"
        );
        assert!(!data.join("content/org.example.movies.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_what_wasnt_announced() {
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
        let p = announced(Some("org.example.movies"), Some("1.0.0"), &good);
        let mut tampered = good.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(
            matches!(verify(&p, &tampered), Err(Error::Mismatch(_))),
            "another SHA-256"
        );
        assert!(
            matches!(verify(&p, &good[1..]), Err(Error::Mismatch(_))),
            "another size"
        );

        let refused = |files: &[(&str, u32, &[u8])], id: Option<&str>, version: Option<&str>| {
            let bytes = package(files);
            let r = install(&announced(id, version, &bytes), &bytes, &apps, None, any);
            assert!(matches!(r, Err(Error::Package(_))), "{r:?}");
            assert_eq!(
                fs::read_dir(&apps).unwrap().count(),
                0,
                "nothing left behind"
            );
        };
        let m = manifest("org.example.movies", "1.0.0");
        let files: &[(&str, u32, &[u8])] = &[
            ("app.toml", 0o644, m.as_bytes()),
            ("bin/movies", 0o755, b"x"),
        ];
        refused(files, Some("org.example.other"), Some("1.0.0"));
        refused(files, Some("org.example.movies"), Some("2.0.0"));
        refused(&[("app.toml", 0o644, m.as_bytes())], None, None);
        refused(&[("readme.txt", 0o644, b"not an app")], None, None);
        let outside = m.replace("bin/movies", "/usr/bin/sh");
        refused(&[("app.toml", 0o644, outside.as_bytes())], None, None);

        // `accept` refuses it (an id taken by another app).
        let r = install(&announced(None, None, &good), &good, &apps, None, |m| {
            Err(format!("{} is taken", m.id))
        });
        assert_eq!(r, Err(Error::Package("org.example.movies is taken".into())));
        assert_eq!(fs::read_dir(&apps).unwrap().count(), 0);

        // A link in the archive.
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "app.toml", "/etc/passwd").unwrap();
        let link = b.into_inner().unwrap().finish().unwrap();
        assert!(matches!(
            install(&announced(None, None, &link), &link, &apps, None, any),
            Err(Error::Package(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn touches_only_installed_apps_folders() {
        let apps = Path::new("/data/apps");
        assert!(inside(Path::new("/data/apps/dev.dimmarr.jellyfin"), apps).is_ok());
        assert!(inside(Path::new("/usr/share/matte/apps/files"), apps).is_err());
        assert!(inside(Path::new("/data/apps"), apps).is_err());
        assert!(inside(Path::new("/data/apps/.x.new"), apps).is_err());
        assert!(inside(Path::new("/data/apps/a/b"), apps).is_err());
    }
}
