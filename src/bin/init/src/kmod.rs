//! Kernel modules a board loads before any service starts, and the device
//! files their drivers don't make (decision 0046: the NVIDIA board, whose
//! driver can't be built into the kernel).
//!
//! `[[module]]`: a module by name, found under /lib/modules/<release>
//! (where Buildroot installs out-of-tree modules), loaded with
//! `finit_module` in file order, with its parameters. No modprobe, no
//! dependency resolution: the list is in the order the modules need.
//!
//! `[[node]]`: a character device file for a driver that registers its
//! numbers but makes no device (devtmpfs only gets those that do; there is
//! no udev, decision 0006). The major comes from /proc/devices by the
//! driver's name there, once its module is loaded.

use super::*;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModuleSpec {
    /// The module's name: "nvidia-drm" (its file nvidia-drm.ko).
    pub(super) name: String,
    /// Its parameters, as modprobe takes them: "modeset=1 fbdev=0".
    #[serde(default)]
    pub(super) params: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NodeSpec {
    pub(super) path: String,
    /// The driver's name in /proc/devices ("Character devices").
    pub(super) driver: String,
    pub(super) minor: u32,
    /// Octal, e.g. "0666". Default 0600.
    #[serde(default)]
    pub(super) mode: Option<String>,
}

/// The running kernel's release ("7.3.7").
fn release() -> Option<String> {
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut u) } != 0 {
        return None;
    }
    let r = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) };
    Some(r.to_string_lossy().into_owned())
}

/// Every `.ko` under `dir`, at any depth.
fn module_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => module_files(&p, out),
            Ok(_) if p.extension().is_some_and(|x| x == "ko") => out.push(p),
            _ => {}
        }
    }
}

/// The file of module `name` among `files`: "nvidia-drm" and "nvidia_drm"
/// are the same module, as the kernel sees it.
fn find_module<'a>(files: &'a [PathBuf], name: &str) -> Option<&'a PathBuf> {
    let norm = |s: &str| s.replace('-', "_");
    let want = norm(name);
    files.iter().find(|p| {
        p.file_stem()
            .is_some_and(|s| norm(&s.to_string_lossy()) == want)
    })
}

pub(super) fn load_modules(mods: &[ModuleSpec]) {
    if mods.is_empty() {
        return;
    }
    let Some(rel) = release() else {
        log::error!("modules: no kernel release");
        return;
    };
    let mut files = Vec::new();
    module_files(&Path::new("/lib/modules").join(&rel), &mut files);
    for m in mods {
        let Some(path) = find_module(&files, &m.name) else {
            log::error!("modules: {} isn't in /lib/modules/{rel}", m.name);
            continue;
        };
        let t = Instant::now();
        match load(path, &m.params) {
            Ok(()) => log::info!("modules: {} loaded in {:?}", m.name, t.elapsed()),
            Err(e) => log::error!("modules: {} ({}): {e}", m.name, path.display()),
        }
    }
}

fn load(path: &Path, params: &str) -> std::io::Result<()> {
    let f = File::open(path)?;
    let p = std::ffi::CString::new(params)
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let r = unsafe { libc::syscall(libc::SYS_finit_module, f.as_raw_fd(), p.as_ptr(), 0) };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        // Loaded already (init restarted in development): fine.
        if e.raw_os_error() != Some(libc::EEXIST) {
            return Err(e);
        }
    }
    Ok(())
}

/// The character devices of /proc/devices: (major, driver name).
fn char_majors(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .skip_while(|l| !l.starts_with("Character devices:"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let (n, name) = l.trim().split_once(' ')?;
            Some((n.parse().ok()?, name.trim().to_string()))
        })
        .collect()
}

pub(super) fn make_nodes(nodes: &[NodeSpec]) {
    use std::os::unix::fs::PermissionsExt;
    if nodes.is_empty() {
        return;
    }
    let majors = char_majors(&std::fs::read_to_string("/proc/devices").unwrap_or_default());
    for n in nodes {
        let Some(&(major, _)) = majors.iter().find(|(_, d)| *d == n.driver) else {
            log::error!("devices: no driver {} for {}", n.driver, n.path);
            continue;
        };
        let mode = n
            .mode
            .as_deref()
            .and_then(|m| u32::from_str_radix(m, 8).ok())
            .unwrap_or(0o600);
        let Ok(c) = std::ffi::CString::new(n.path.as_str()) else {
            continue;
        };
        let dev = libc::makedev(major, n.minor);
        if unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | mode, dev) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EEXIST) {
                log::error!("devices: {}: {e}", n.path);
                continue;
            }
        }
        // mknod's mode goes through the umask.
        let _ = std::fs::set_permissions(&n.path, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_are_found_by_name_dashes_or_not() {
        let files = [
            PathBuf::from("/lib/modules/7.3.7/updates/nvidia.ko"),
            PathBuf::from("/lib/modules/7.3.7/updates/nvidia-drm.ko"),
            PathBuf::from("/lib/modules/7.3.7/updates/nvidia-modeset.ko"),
        ];
        assert_eq!(find_module(&files, "nvidia"), Some(&files[0]));
        assert_eq!(find_module(&files, "nvidia_drm"), Some(&files[1]));
        assert_eq!(find_module(&files, "nvidia-modeset"), Some(&files[2]));
        assert_eq!(find_module(&files, "nvidia-uvm"), None);
    }

    #[test]
    fn majors_come_from_the_character_devices_only() {
        let text = "Character devices:\n  1 mem\n195 nvidia\n195 nvidiactl\n 226 drm\n511 nvidia-uvm\n\nBlock devices:\n  8 sd\n259 blkext\n";
        let m = char_majors(text);
        assert!(m.contains(&(195, "nvidiactl".into())));
        assert!(m.contains(&(511, "nvidia-uvm".into())));
        assert!(m.contains(&(1, "mem".into())));
        assert!(!m.iter().any(|(_, d)| d == "sd"));
    }
}
