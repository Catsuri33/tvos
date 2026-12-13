//! services.toml: the mounts, folders and services init runs.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub(super) hostname: Option<String>,
    #[serde(default)]
    pub(super) mount: Vec<MountSpec>,
    /// Directories to create after mounting (runtime dirs on /run, state
    /// dirs on /data).
    #[serde(default)]
    pub(super) dir: Vec<DirSpec>,
    /// Kernel modules loaded before the services (decision 0046).
    #[serde(default)]
    pub(super) module: Vec<ModuleSpec>,
    /// Device files for drivers that make none (decision 0046).
    #[serde(default)]
    pub(super) node: Vec<NodeSpec>,
    #[serde(default)]
    pub(super) service: Vec<ServiceSpec>,
}

/// Extra services from `services.d/*.toml` next to the main file (a board
/// adds its own without copying the whole list). Appended in file order.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExtraConfig {
    #[serde(default)]
    pub(super) dir: Vec<DirSpec>,
    #[serde(default)]
    pub(super) module: Vec<ModuleSpec>,
    #[serde(default)]
    pub(super) node: Vec<NodeSpec>,
    #[serde(default)]
    pub(super) service: Vec<ServiceSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirSpec {
    pub(super) path: String,
    /// Octal, e.g. "0700". Default 0755.
    #[serde(default)]
    pub(super) mode: Option<String>,
}

pub(super) fn load_config(path: &str) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut cfg: Config = toml::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let dir = Path::new(path)
        .parent()
        .unwrap_or(Path::new("/"))
        .join("services.d");
    let mut extra: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect()
        })
        .unwrap_or_default();
    extra.sort();
    for p in extra {
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let x: ExtraConfig = toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        cfg.dir.extend(x.dir);
        cfg.module.extend(x.module);
        cfg.node.extend(x.node);
        cfg.service.extend(x.service);
    }
    Ok(cfg)
}

pub(super) fn make_dirs(dirs: &[DirSpec]) {
    use std::os::unix::fs::PermissionsExt;
    for d in dirs {
        let mode = d
            .mode
            .as_deref()
            .and_then(|m| u32::from_str_radix(m, 8).ok())
            .unwrap_or(0o755);
        match std::fs::create_dir_all(&d.path) {
            Ok(()) => {
                let _ = std::fs::set_permissions(&d.path, std::fs::Permissions::from_mode(mode));
            }
            Err(e) => log::error!("mkdir {}: {e}", d.path),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MountSpec {
    pub(super) source: String,
    pub(super) target: String,
    pub(super) fstype: String,
    #[serde(default)]
    pub(super) options: String,
    /// Mount a tmpfs instead if this fails (keeps the UI usable).
    #[serde(default)]
    pub(super) fallback_tmpfs: bool,
    /// ext4 features the filesystem must have (`verity`, `quota`,
    /// `project`): added with tune2fs before it is mounted, when it lacks
    /// them (a data partition made before sandboxed apps, decision 0038).
    #[serde(default)]
    pub(super) ext4_features: Vec<String>,
    /// Grow the partition to the end of its disk, then the ext4 filesystem
    /// on it, once (the image ships a small data partition; decision 0054).
    /// Done after mounting; `<target>/.grown` marks it done.
    #[serde(default)]
    pub(super) grow: bool,
    /// Skip it, quietly, when the target doesn't exist (efivarfs, on the
    /// boards that boot without UEFI).
    #[serde(default)]
    pub(super) optional: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceSpec {
    pub(super) name: String,
    pub(super) exec: Vec<String>,
    #[serde(default)]
    pub(super) env: HashMap<String, String>,
    /// Wait for this socket (under the run dir) before starting the next service.
    #[serde(default)]
    pub(super) ready_socket: Option<String>,
    /// Or for this absolute path to exist (e.g. a D-Bus socket).
    #[serde(default)]
    pub(super) ready_path: Option<String>,
    /// Start only once the services before it are ready (their
    /// `ready_socket`/`ready_path`), the default. `false`: start right
    /// after the previous one, for a service that needs none of them.
    #[serde(default = "yes")]
    pub(super) after_ready: bool,
}

pub(super) fn yes() -> bool {
    true
}
