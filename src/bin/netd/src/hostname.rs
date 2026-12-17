//! The box's hostname, made from its name in Settings (issue #183): what
//! DHCP tells the router, Tailscale's machine name, what apps are told.
//! init sets services.toml's at boot; netd sets the name's before any link
//! is configured, and again whenever the name changes.

use std::sync::OnceLock;
use matte_ipc::Wake;

static WAKE: OnceLock<Wake> = OnceLock::new();

/// Set the hostname from the saved name, now.
pub fn apply() {
    set(&matte_settings::Store::open().get().hostname());
}

/// Follow the name, forever (in its own thread).
pub fn run() {
    let wake = WAKE.get_or_init(Wake::new);
    let mut settings = matte_settings::Reader::watched(|| {
        if let Some(w) = WAKE.get() {
            w.wake();
        }
    });
    loop {
        set(&settings.get().hostname());
        wake.wait(None);
    }
}

fn set(name: &str) {
    if crate::lease::hostname() == name {
        return;
    }
    let r = unsafe { libc::sethostname(name.as_ptr().cast(), name.len()) };
    if r == 0 {
        log::info!("hostname: {name}");
    } else {
        log::warn!("sethostname {name}: {}", std::io::Error::last_os_error());
    }
}
