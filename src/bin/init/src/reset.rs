//! Resets asked for from Settings (decision 0054), done at boot right
//! after the data partition is mounted, before any service runs.

use super::*;
use matte_settings::reset;

/// Does the reset `.reset` on the just-mounted data partition asks for.
/// `dev` is its block device, `mount_again` mounts it as it was.
pub(super) fn at_boot(dev: &str, m: &MountSpec, mount_again: &dyn Fn() -> std::io::Result<()>) {
    let data = Path::new(&m.target);
    match reset::pending(data) {
        None => {}
        Some(ResetLevel::Settings) => {
            log::warn!("reset: settings, networks, VPNs and pairings");
            reset::reset_settings(data);
        }
        Some(ResetLevel::All) => {
            log::warn!("reset: erasing {dev}");
            format(dev, m, mount_again);
        }
    }
}

/// Erase All: unmount, make the filesystem again (same label, the features
/// the config asks for), mount it again. If the device can't be formatted
/// (no label to give it, not a device), the request is dropped and the box
/// starts as it was: better than trying again at every boot.
fn format(dev: &str, m: &MountSpec, mount_again: &dyn Fn() -> std::io::Result<()>) {
    let data = Path::new(&m.target);
    let Some(args) = mkfs_args(dev, m) else {
        log::error!("reset: {} is not a labelled device; not erased", m.source);
        let _ = std::fs::remove_file(data.join(reset::REQUEST));
        return;
    };
    let target = std::ffi::CString::new(m.target.as_str()).expect("no NUL in a mount target");
    if unsafe { libc::umount2(target.as_ptr(), 0) } != 0 {
        log::error!(
            "reset: can't unmount {}: {}; not erased",
            m.target,
            std::io::Error::last_os_error()
        );
        let _ = std::fs::remove_file(data.join(reset::REQUEST));
        return;
    }
    match Command::new("/sbin/mkfs.ext4").args(&args).output() {
        Ok(o) if o.status.success() => log::warn!("reset: {dev} erased"),
        Ok(o) => log::error!(
            "reset: mkfs.ext4 {dev} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => log::error!("reset: no mkfs.ext4 ({e})"),
    }
    // Erased or not, the partition is mounted again: if mkfs failed it is
    // as it was, request included, and the next boot tries again.
    if let Err(e) = mount_again() {
        log::error!("reset: can't mount {dev} on {} again: {e}", m.target);
    }
}

/// mkfs.ext4's arguments to make `m`'s filesystem again on `dev`, as the
/// image's post-image scripts make it.
pub(super) fn mkfs_args(dev: &str, m: &MountSpec) -> Option<Vec<String>> {
    let label = m.source.strip_prefix("LABEL=")?;
    if !dev.starts_with("/dev/") || m.fstype != "ext4" {
        return None;
    }
    let mut args: Vec<String> = ["-F", "-q", "-L", label, "-b", "4096"]
        .map(String::from)
        .into();
    if !m.ext4_features.is_empty() {
        args.push("-O".into());
        args.push(m.ext4_features.join(","));
    }
    args.push(dev.into());
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(source: &str) -> MountSpec {
        MountSpec {
            source: source.into(),
            target: "/data".into(),
            fstype: "ext4".into(),
            options: "noexec".into(),
            fallback_tmpfs: true,
            ext4_features: vec!["verity".into(), "quota".into(), "project".into()],
        }
    }

    #[test]
    fn mkfs_keeps_label_and_features() {
        assert_eq!(
            mkfs_args("/dev/mmcblk0p3", &data("LABEL=data")).unwrap(),
            [
                "-F",
                "-q",
                "-L",
                "data",
                "-b",
                "4096",
                "-O",
                "verity,quota,project",
                "/dev/mmcblk0p3"
            ]
        );
    }

    #[test]
    fn mkfs_only_on_a_labelled_device() {
        // Not found by label: init mounted the label string itself.
        assert!(mkfs_args("LABEL=data", &data("LABEL=data")).is_none());
        assert!(mkfs_args("/dev/vdb", &data("/dev/vdb")).is_none());
        let mut tmp = data("LABEL=data");
        tmp.fstype = "tmpfs".into();
        assert!(mkfs_args("/dev/vdb", &tmp).is_none());
    }
}
