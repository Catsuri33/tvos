//! Safe mode (decision 0055): whether this boot is one, and asking for the
//! next one to be.
//!
//! The next boot is asked for with `/data/.safe-mode`, holding the reason.
//! It is read once and removed: a restart from safe mode is a normal one.

use super::*;

/// The request's file name, in the data directory.
pub(super) const REQUEST: &str = ".safe-mode";

/// The shell stopping this many times within a minute (init's restart
/// window) makes the box restart in safe mode.
pub(super) const CRASHES: usize = 3;

/// This boot's mode, from the kernel command line, the request a previous
/// boot left, and whether the data partition mounted.
pub(super) fn decide(cmdline: &str, request: Option<&str>, data_mounted: bool) -> Option<SafeMode> {
    if !data_mounted {
        return Some(SafeMode::NoData);
    }
    if let Some(r) = request.and_then(SafeMode::parse) {
        return Some(r);
    }
    cmdline
        .split_whitespace()
        .any(|w| w == "matte.safe")
        .then_some(SafeMode::Asked)
}

/// At boot, before any service starts: decides, then tells every service
/// through the environment they inherit and `<run dir>/safe-mode`.
pub(super) fn at_boot(data_mounted: bool) -> Option<SafeMode> {
    let path = matte_settings::data_dir().join(REQUEST);
    let request = std::fs::read_to_string(&path).ok();
    if request.is_some() {
        let _ = std::fs::remove_file(&path);
    }
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let mode = decide(&cmdline, request.as_deref(), data_mounted)?;
    log::warn!("safe mode: {} ({})", mode.as_str(), mode.reason());
    // Single-threaded still: no other thread reads the environment.
    std::env::set_var(SAFE_MODE_ENV, mode.as_str());
    let _ = std::fs::create_dir_all(run_dir());
    let _ = std::fs::write(run_dir().join("safe-mode"), mode.as_str());
    Some(mode)
}

/// Asks for safe mode at the next boot. Fails where nothing would keep the
/// request (the data partition on a tmpfs).
pub(super) fn request(mode: SafeMode) -> std::io::Result<()> {
    let data = matte_settings::data_dir();
    let tmp = data.join(".safe-mode.tmp");
    std::fs::write(&tmp, mode.as_str())?;
    std::fs::File::open(&tmp)?.sync_all()?;
    std::fs::rename(&tmp, data.join(REQUEST))?;
    std::fs::File::open(&data)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_data_comes_first() {
        assert_eq!(decide("quiet", None, false), Some(SafeMode::NoData));
        assert_eq!(
            decide("matte.safe", Some("crashes"), false),
            Some(SafeMode::NoData)
        );
    }

    #[test]
    fn a_request_then_the_command_line() {
        assert_eq!(
            decide("quiet", Some("crashes"), true),
            Some(SafeMode::Crashes)
        );
        assert_eq!(
            decide("root=x matte.safe quiet", None, true),
            Some(SafeMode::Asked)
        );
        assert_eq!(decide("quiet", Some("nonsense"), true), None);
        // Only the whole word.
        assert_eq!(decide("matte.safer", None, true), None);
        assert_eq!(decide("quiet", None, true), None);
    }
}
