//! What the box is and where its updates come from.
//!
//! - `/etc/matte/update.toml`: the registry repository of system releases
//!   (a manufacturer can host its own) and plain-HTTP hosts for tests;
//! - `/etc/matte/board`, `/etc/matte/version`: written into the image by
//!   `post-build.sh`;
//! - `/etc/matte/update-keys/*.pem`: the system's signing keys, in the
//!   image, so only a release signed by the previous one's keys installs.
//!   A key id listed in `/etc/matte/update-keys/revoked` verifies nothing
//!   (decision 0036's rules: rotate by adding, revoke by listing).

use matte_app_trust::PublicKey;
use matte_release::Version;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_REFERENCE: &str = "ghcr.io/richarddorian/matte-system";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    #[serde(default = "default_reference")]
    pub reference: String,
    #[serde(default)]
    pub insecure: Vec<String>,
    /// Hours between checks (6 by default), give or take a tenth.
    #[serde(default = "default_hours")]
    pub check_hours: u64,
}

fn default_reference() -> String {
    DEFAULT_REFERENCE.into()
}

fn default_hours() -> u64 {
    6
}

impl Default for File {
    fn default() -> Self {
        File {
            reference: default_reference(),
            insecure: vec![],
            check_hours: default_hours(),
        }
    }
}

/// Where everything is; tests point it into a temporary directory.
#[derive(Debug, Clone)]
pub struct Paths {
    pub etc: PathBuf,
    pub state: PathBuf,
    pub run: PathBuf,
    pub cmdline: PathBuf,
    /// The registry sign-ins appd keeps (decision 0053).
    pub credentials: PathBuf,
    /// The viewer's settings: whether updates are automatic.
    pub settings: PathBuf,
}

impl Paths {
    pub fn system() -> Paths {
        Paths {
            etc: "/etc/matte".into(),
            state: "/data/update".into(),
            run: matte_ipc::run_dir(),
            cmdline: "/proc/cmdline".into(),
            credentials: "/data/appd/credentials.json".into(),
            settings: matte_settings::data_dir().join("settings.toml"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub file: File,
    pub board: String,
    pub version: Version,
}

impl Config {
    pub fn load(p: &Paths) -> Result<Config, String> {
        let file = match std::fs::read_to_string(p.etc.join("update.toml")) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("update.toml: {e}"))?,
            Err(_) => File::default(),
        };
        let read = |name: &str| {
            std::fs::read_to_string(p.etc.join(name))
                .map(|s| s.trim().to_string())
                .map_err(|e| format!("{}: {e}", p.etc.join(name).display()))
        };
        let board = read("board")?;
        let version = read("version")?;
        let version = Version::parse(&version)
            .ok_or_else(|| format!("/etc/matte/version: {version:?} is not a version"))?;
        Ok(Config {
            file,
            board,
            version,
        })
    }
}

/// The system keys that may sign a release: every `<id>.pem` in `dir`,
/// less the ids listed in `dir/revoked`. None is an error: an image
/// without keys installs nothing.
pub fn keys(dir: &Path) -> Result<Vec<PublicKey>, String> {
    let revoked: Vec<String> = std::fs::read_to_string(dir.join("revoked"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "pem"))
        .collect();
    names.sort();
    let mut out = Vec::new();
    for p in names {
        let id = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if revoked.contains(&id) {
            continue;
        }
        let pem = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        match PublicKey::from_pem(&id, &pem) {
            Ok(k) => out.push(k),
            Err(e) => log::warn!("{}: {e}", p.display()),
        }
    }
    if out.is_empty() {
        return Err(format!("no system key in {}", dir.display()));
    }
    Ok(out)
}

/// appd's sign-in for the registry `reference` is on, if any (read only;
/// a `github.com` token also opens `ghcr.io`).
pub fn login_for(credentials: &Path, reference: &str) -> Option<matte_oci::Login> {
    #[derive(Deserialize)]
    struct Entry {
        username: String,
        secret: String,
    }
    #[derive(Deserialize)]
    struct Creds {
        hosts: std::collections::BTreeMap<String, Entry>,
    }
    let host = matte_oci::registry_host(reference)?;
    let c: Creds = serde_json::from_slice(&std::fs::read(credentials).ok()?).ok()?;
    let e = c.hosts.get(&host).or_else(|| {
        (host == "ghcr.io")
            .then(|| c.hosts.get("github.com"))
            .flatten()
    })?;
    Some(matte_oci::Login {
        username: e.username.clone(),
        secret: e.secret.clone(),
    })
}
