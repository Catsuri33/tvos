//! storage.toml: which user drives are mounted, and how.

use super::*;

/// A filesystem the box mounts, by its kernel name.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageFs {
    /// Kernel filesystem name, as passed to mount(2): vfat, exfat, ntfs3, ext4,
    /// udf, iso9660.
    #[serde(rename = "type")]
    pub fstype: String,
    /// Shown to the user, e.g. "FAT32".
    pub name: String,
    /// Filesystem-specific mount data, e.g. "utf8=1".
    #[serde(default)]
    pub options: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoragePolicy {
    /// Directory (on a tmpfs) under which drives are mounted, one per device.
    pub mount_root: PathBuf,
    /// Mount drives read-only. nosuid, nodev and noexec are always set.
    pub read_only: bool,
    /// Filesystem labels that belong to the system wherever they are found.
    pub system_labels: Vec<String>,
    pub filesystem: Vec<StorageFs>,
}

/// Filesystems devd knows how to mount.
pub const KNOWN_FILESYSTEMS: [&str; 6] = ["vfat", "exfat", "ntfs3", "ext4", "udf", "iso9660"];

impl StoragePolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("storage.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        if !self.mount_root.is_absolute() {
            return Err(invalid(path, "mount_root must be an absolute path"));
        }
        for f in &self.filesystem {
            if !KNOWN_FILESYSTEMS.contains(&f.fstype.as_str()) {
                return Err(invalid(path, format!("unknown filesystem `{}`", f.fstype)));
            }
        }
        Ok(())
    }

    pub fn fs(&self, fstype: &str) -> Option<&StorageFs> {
        self.filesystem.iter().find(|f| f.fstype == fstype)
    }
}
