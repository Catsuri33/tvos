//! What the viewer reads when something fails (issue #147, decision 0062).
//!
//! A message says what failed, in plain words. The technical reason (a
//! signature that doesn't match, an HTTP status, an errno...) goes to the
//! log, and on screen only when Settings > Diagnostics > Show error details
//! is on.

use std::fmt::Display;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a read of the switch is trusted: a message built in a loop
/// doesn't read the file each time, and a change in Settings shows within
/// a second.
const FRESH: Duration = Duration::from_secs(1);

static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// Whether error details are shown: the settings file's switch, read at
/// most once a second. A missing or unreadable file means off.
pub fn error_details() -> bool {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match *cache {
        Some((at, on)) if at.elapsed() < FRESH => on,
        _ => {
            let on = std::fs::read_to_string(crate::data_dir().join("settings.toml"))
                .ok()
                .and_then(|text| toml::from_str::<crate::Settings>(&text).ok())
                .is_some_and(|s| s.show_error_details);
            *cache = Some((Instant::now(), on));
            on
        }
    }
}

/// `what` failed: alone, or followed by `: reason` when details are shown.
pub fn failure(what: impl Display, reason: impl Display) -> String {
    failure_if(error_details(), what, reason)
}

/// ` (reason)` when details are shown, else nothing: a reason inside a
/// sentence ("Couldn't refresh (timed out): showing the copy kept").
pub fn why(reason: impl Display) -> String {
    why_if(error_details(), reason)
}

/// The reason alone when details are shown, else `plain`: for a message
/// that is nothing but the reason.
pub fn reason_or(reason: impl Display, plain: impl Display) -> String {
    if error_details() {
        reason.to_string()
    } else {
        plain.to_string()
    }
}

fn failure_if(on: bool, what: impl Display, reason: impl Display) -> String {
    if on {
        format!("{what}: {reason}")
    } else {
        what.to_string()
    }
}

fn why_if(on: bool, reason: impl Display) -> String {
    if on {
        format!(" ({reason})")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_shows_only_when_asked() {
        assert_eq!(
            failure_if(false, "Couldn't install Foo", "bad signature"),
            "Couldn't install Foo"
        );
        assert_eq!(
            failure_if(true, "Couldn't install Foo", "bad signature"),
            "Couldn't install Foo: bad signature"
        );
        assert_eq!(why_if(false, "timed out"), "");
        assert_eq!(why_if(true, "timed out"), " (timed out)");
    }
}
