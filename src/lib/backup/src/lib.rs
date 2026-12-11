//! Backups (decision 0056): the box's settings and networks in one file,
//! encrypted with a passphrase unless the viewer says not to, and
//! restoring them.
//!
//! A backup is a gzipped tar holding `manifest.toml`, then the files of
//! each category under `data/`, by their path on the data partition. An
//! encrypted one is that, in an age file with a passphrase (scrypt).
//!
//! Restoring is done in two steps, as a reset is (decision 0054): the
//! chosen categories are written to `.restore/` on the data partition,
//! then init moves them in place at the next boot, before any service
//! has the files open.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The format this code writes, and the newest it reads.
pub const FORMAT: u32 = 1;

/// A backup's file name ends so.
pub const EXTENSION: &str = "matte-backup";

/// Larger is not a backup of this box: refused before it is read whole.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Where a restore waits for the next boot, in the data directory.
pub const STAGED: &str = ".restore";

/// scrypt's work factor (2^16: 64 MiB, about a second on a Raspberry Pi
/// 4). A backup made on a fast PC must still open on a slow box.
const WORK_FACTOR: u8 = 16;

/// What a backup can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// settings.toml: every setting, Home's arrangement included.
    Settings,
    /// iwd's saved networks, their passwords with them.
    Wifi,
    /// WireGuard configurations, their private keys with them.
    Vpn,
}

impl Category {
    pub const ALL: [Category; 3] = [Category::Settings, Category::Wifi, Category::Vpn];

    /// Its files or folders, relative to the data directory.
    pub fn paths(self) -> &'static [&'static str] {
        match self {
            Category::Settings => &["settings.toml"],
            Category::Wifi => &["iwd"],
            Category::Vpn => &["wireguard"],
        }
    }

    /// Holds passwords or keys: an unencrypted backup of it is readable by
    /// whoever has the drive.
    pub fn secret(self) -> bool {
        matches!(self, Category::Wifi | Category::Vpn)
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Settings => "Settings",
            Category::Wifi => "Wi-Fi networks",
            Category::Vpn => "VPNs",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// Matte's version that made it.
    pub version: String,
    /// When, in seconds since 1970.
    pub created: u64,
    pub categories: Vec<Category>,
    pub encrypted: bool,
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Not a backup, or a damaged one.
    Invalid(String),
    /// Encrypted, and no passphrase was given.
    NeedsPassphrase,
    WrongPassphrase,
    /// Made by a newer Matte.
    TooNew(u32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Invalid(why) => write!(f, "not a backup this box can read: {why}"),
            Error::NeedsPassphrase => {
                write!(f, "this backup is encrypted: its passphrase is needed")
            }
            Error::WrongPassphrase => write!(f, "wrong passphrase"),
            Error::TooNew(n) => write!(f, "made by a newer Matte (format {n})"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Invalid(e.to_string())
}

/// age files start so.
fn is_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(b"age-encryption.org/")
}

/// Writes a backup of `categories` from `data` to `out`, encrypted when
/// `passphrase` is given. The categories with nothing on this box are left
/// out of it (and of its manifest).
pub fn export(
    data: &Path,
    categories: &[Category],
    passphrase: Option<&str>,
    created: u64,
    out: &mut impl Write,
) -> Result<Manifest, Error> {
    let mut categories: Vec<Category> = categories
        .iter()
        .copied()
        .filter(|c| c.paths().iter().any(|p| data.join(p).exists()))
        .collect();
    categories.sort();
    categories.dedup();
    let manifest = Manifest {
        format: FORMAT,
        version: env!("CARGO_PKG_VERSION").into(),
        created,
        categories: categories.clone(),
        encrypted: passphrase.is_some(),
    };

    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(false);
    let text = toml::to_string(&manifest).map_err(invalid)?;
    let mut h = tar::Header::new_gnu();
    h.set_size(text.len() as u64);
    h.set_mode(0o600);
    h.set_mtime(created);
    h.set_cksum();
    tar.append_data(&mut h, "manifest.toml", text.as_bytes())?;
    for c in &categories {
        for p in c.paths() {
            let src = data.join(p);
            let name = Path::new("data").join(p);
            if src.is_dir() {
                tar.append_dir_all(&name, &src)?;
            } else if src.is_file() {
                tar.append_path_with_name(&src, &name)?;
            }
        }
    }
    let plain = tar.into_inner()?.finish()?;

    match passphrase {
        None => out.write_all(&plain)?,
        Some(p) => {
            let mut r = age::scrypt::Recipient::new(age::secrecy::SecretString::from(p.to_owned()));
            r.set_work_factor(WORK_FACTOR);
            let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))
                .map_err(invalid)?;
            let mut w = enc.wrap_output(&mut *out)?;
            w.write_all(&plain)?;
            w.finish()?;
        }
    }
    Ok(manifest)
}

/// A backup, read and opened.
pub struct Backup {
    pub manifest: Manifest,
    /// The gzipped tar.
    archive: Vec<u8>,
}

/// Is the backup at `path` encrypted? Read before asking for a passphrase.
pub fn encrypted(path: &Path) -> Result<bool, Error> {
    let mut head = [0u8; 32];
    let n = std::fs::File::open(path)?.read(&mut head)?;
    Ok(is_encrypted(&head[..n]))
}

/// Reads and opens the backup at `path`.
pub fn open(path: &Path, passphrase: Option<&str>) -> Result<Backup, Error> {
    let f = std::fs::File::open(path)?;
    if f.metadata()?.len() > MAX_BYTES {
        return Err(Error::Invalid("too large".into()));
    }
    let mut bytes = Vec::new();
    f.take(MAX_BYTES).read_to_end(&mut bytes)?;
    open_bytes(&bytes, passphrase)
}

fn open_bytes(bytes: &[u8], passphrase: Option<&str>) -> Result<Backup, Error> {
    let archive = if is_encrypted(bytes) {
        let p = passphrase.ok_or(Error::NeedsPassphrase)?;
        let d = age::Decryptor::new(bytes).map_err(invalid)?;
        if !d.is_scrypt() {
            return Err(Error::Invalid(
                "encrypted for someone, not with a passphrase".into(),
            ));
        }
        let mut id = age::scrypt::Identity::new(age::secrecy::SecretString::from(p.to_owned()));
        id.set_max_work_factor(WORK_FACTOR + 4);
        let mut r = d
            .decrypt(std::iter::once(&id as &dyn age::Identity))
            .map_err(|e| match e {
                age::DecryptError::DecryptionFailed | age::DecryptError::NoMatchingKeys => {
                    Error::WrongPassphrase
                }
                e => invalid(e),
            })?;
        let mut out = Vec::new();
        r.by_ref().take(MAX_BYTES).read_to_end(&mut out)?;
        out
    } else {
        bytes.to_vec()
    };
    let manifest = read_manifest(&archive)?;
    if manifest.format > FORMAT {
        return Err(Error::TooNew(manifest.format));
    }
    Ok(Backup { manifest, archive })
}

fn entries(archive: &[u8]) -> tar::Archive<flate2::read::GzDecoder<&[u8]>> {
    tar::Archive::new(flate2::read::GzDecoder::new(archive))
}

fn read_manifest(archive: &[u8]) -> Result<Manifest, Error> {
    let mut a = entries(archive);
    for e in a.entries().map_err(invalid)? {
        let mut e = e.map_err(invalid)?;
        if e.path().map_err(invalid)?.as_ref() == Path::new("manifest.toml") {
            let mut text = String::new();
            e.by_ref().take(64 * 1024).read_to_string(&mut text)?;
            return toml::from_str(&text).map_err(invalid);
        }
    }
    Err(Error::Invalid("no manifest".into()))
}

/// The category an entry of the archive belongs to (`data/<its path>`).
fn category_of(entry: &Path) -> Option<Category> {
    let rel = entry.strip_prefix("data").ok()?;
    let first = rel.components().next()?.as_os_str().to_str()?;
    Category::ALL
        .into_iter()
        .find(|c| c.paths().contains(&first))
}

/// Writes `categories` of `backup` to `<data>/.restore`, for init to move
/// in place at the next boot ([`apply_staged`]). A restore staged before
/// and not done yet is replaced.
pub fn stage(backup: &Backup, data: &Path, categories: &[Category]) -> Result<(), Error> {
    let staged = data.join(STAGED);
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::create_dir_all(&staged)?;
    let wanted: Vec<Category> = categories
        .iter()
        .copied()
        .filter(|c| backup.manifest.categories.contains(c))
        .collect();
    let mut a = entries(&backup.archive);
    a.set_preserve_permissions(true);
    for e in a.entries().map_err(invalid)? {
        let mut e = e.map_err(invalid)?;
        let path = e.path().map_err(invalid)?.into_owned();
        if !category_of(&path).is_some_and(|c| wanted.contains(&c)) {
            continue;
        }
        // Regular files and folders only: a link could point anywhere.
        if !matches!(
            e.header().entry_type(),
            tar::EntryType::Regular | tar::EntryType::Directory
        ) {
            continue;
        }
        // unpack_in refuses `..` and absolute paths.
        if !e.unpack_in(&staged)? {
            return Err(Error::Invalid(format!(
                "{} leaves the backup",
                path.display()
            )));
        }
    }
    let list: Vec<&str> = wanted
        .iter()
        .map(|c| match c {
            Category::Settings => "settings",
            Category::Wifi => "wifi",
            Category::Vpn => "vpn",
        })
        .collect();
    // Written last: a staged restore without it is an unfinished one.
    std::fs::write(staged.join("categories"), list.join("\n"))?;
    sync_dir(&staged);
    sync_dir(data);
    Ok(())
}

fn sync_dir(dir: &Path) {
    if let Ok(f) = std::fs::File::open(dir) {
        let _ = f.sync_all();
    }
}

/// At boot, before any service starts (init): moves a staged restore in
/// place, category by category, replacing what is there. An unfinished
/// one (no `categories`) is dropped. Returns what was restored.
pub fn apply_staged(data: &Path) -> Vec<Category> {
    let staged = data.join(STAGED);
    let Ok(list) = std::fs::read_to_string(staged.join("categories")) else {
        if staged.exists() {
            log::warn!("restore: unfinished, dropped");
            let _ = std::fs::remove_dir_all(&staged);
        }
        return vec![];
    };
    let mut done = vec![];
    for name in list.lines() {
        let c = match name.trim() {
            "settings" => Category::Settings,
            "wifi" => Category::Wifi,
            "vpn" => Category::Vpn,
            _ => continue,
        };
        for p in c.paths() {
            let (from, to): (PathBuf, PathBuf) = (staged.join("data").join(p), data.join(p));
            if !from.exists() {
                continue;
            }
            let _ = std::fs::remove_dir_all(&to).or_else(|_| std::fs::remove_file(&to));
            if let Err(e) = std::fs::rename(&from, &to) {
                log::error!("restore: {}: {e}", to.display());
            }
        }
        log::warn!("restore: {} restored", c.label());
        done.push(c);
    }
    let _ = std::fs::remove_dir_all(&staged);
    sync_dir(data);
    done
}

#[cfg(test)]
mod tests;
