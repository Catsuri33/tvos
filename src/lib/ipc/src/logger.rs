//! Minimal logger: `<service> <level> message` on stderr.
//!
//! On the box, init collects each service's stderr: it goes to the console
//! and to `/run/log/<service>.log` (development builds: the boot's folder in
//! `/data/log`), so there is exactly one place logs go.

use log::{Level, LevelFilter, Log, Metadata, Record};

struct Logger {
    service: &'static str,
    level: LevelFilter,
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        };
        eprintln!("{} {}: {}", self.service, level, record.args());
    }

    fn flush(&self) {}
}

/// A development build (`tvos.dev` on the kernel command line, or
/// `TVOS_DEV=1` on a PC): logs are kept on the data partition and say more
/// about what happens (what the user pressed, playback every few seconds),
/// for debugging a real box.
pub fn development() -> bool {
    static DEV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEV.get_or_init(|| {
        std::env::var("TVOS_DEV").is_ok_and(|v| v == "1")
            || std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| c.split_whitespace().any(|w| w == "tvos.dev"))
    })
}

/// Install the logger. The level comes from `TVOS_LOG` (error, warn, info,
/// debug, trace); without it, `info`.
pub fn init(service: &'static str) {
    let level = match std::env::var("TVOS_LOG").as_deref() {
        Ok("error") => LevelFilter::Error,
        Ok("warn") => LevelFilter::Warn,
        Ok("debug") => LevelFilter::Debug,
        Ok("trace") => LevelFilter::Trace,
        _ => LevelFilter::Info,
    };
    let logger = Box::leak(Box::new(Logger { service, level }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}
