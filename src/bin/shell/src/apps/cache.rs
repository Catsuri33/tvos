//! The apps' caches (`CacheStorage`, decision 0031): emptied, the least
//! recently used values first, when the data partition runs short or an
//! app's cache grows past its share (`policy/apps.toml`, `[cache]`).
//!
//! On a thread of its own, at start and then every `check_secs`: the UI
//! never waits on the disk.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use matte_policy::CachePolicy;
use matte_storage::Limits;

const MIB: u64 = 1 << 20;

static STARTED: AtomicBool = AtomicBool::new(false);

/// What `policy` says, in bytes.
pub fn limits(policy: &CachePolicy) -> Limits {
    Limits {
        min_free: policy.min_free_mb * MIB,
        target_free: policy.target_free_mb * MIB,
        per_app: policy.max_per_app_mb * MIB,
    }
}

/// Start looking after the caches (once: later calls do nothing).
pub fn start(policy: CachePolicy) {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let limits = limits(&policy);
    let every = Duration::from_secs(policy.check_secs);
    let spawned = std::thread::Builder::new()
        .name("app-cache".into())
        .spawn(move || {
            let data = matte_settings::data_dir();
            loop {
                trim_once(&data, &limits);
                std::thread::sleep(every);
            }
        });
    if let Err(e) = spawned {
        log::warn!("apps: caches: {e}");
    }
}

/// Look once: trim if needed. What was taken away, in entries.
pub fn trim_once(data: &Path, limits: &Limits) -> usize {
    let free = match matte_storage::free_bytes(data) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("apps: caches: {}: {e}", data.display());
            return 0;
        }
    };
    let t = matte_storage::trim(&matte_storage::cache_root(data), free, limits);
    if t.entries > 0 {
        log::info!(
            "apps: caches: {} values taken away ({} MiB) with {} MiB free",
            t.entries,
            t.bytes / MIB,
            free / MIB
        );
    }
    t.entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_past_its_share_loses_its_oldest() {
        let data = std::env::temp_dir().join(format!("matte-shell-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let cache =
            matte_storage::CacheStorage::new(matte_storage::cache_dir(&data, "org.example.a"));
        let local =
            matte_storage::LocalStorage::new(data.join("app-data/org.example.a/local-storage"));
        cache.set("old", vec![0u8; 2 * MIB as usize]).unwrap();
        cache.set("new", vec![0u8; MIB as usize]).unwrap();
        local.set("token", vec![0u8; 4 * MIB as usize]).unwrap();
        let old = cache.dir().join("old");
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        // 2 MiB a cache, and never because of the disk (0 free needed).
        let policy = CachePolicy {
            min_free_mb: 0,
            target_free_mb: 0,
            max_per_app_mb: 2,
            check_secs: 60,
        };
        assert_eq!(trim_once(&data, &limits(&policy)), 1);
        assert_eq!(cache.keys().unwrap(), ["new"]);
        assert!(local.contains("token"), "local storage is never touched");
        let _ = std::fs::remove_dir_all(&data);
    }
}
