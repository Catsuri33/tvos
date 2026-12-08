//! tvos-shell: the UI process.
//!
//! Backends:
//! - `kms`      the device: owns /dev/dri, reads /dev/input directly
//! - `desktop`  a window on a development PC (keyboard = remote)
//! - `headless` renders to PNG files from a scripted key sequence (tests)

mod app;
mod apps;
mod data;
mod featured;
mod keyboard;
mod keys;
mod nav;
mod platform;
mod search;
mod services;

slint::include_modules!();

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    static SHELL: RefCell<Option<app::Shell>> = const { RefCell::new(None) };
}

/// Run `f` on the shell state (UI thread only).
pub fn with_shell<R>(f: impl FnOnce(&mut app::Shell) -> R) -> Option<R> {
    SHELL.with(|s| s.borrow_mut().as_mut().map(f))
}

fn usage() -> ! {
    eprintln!(
        "usage: tvos-shell [--backend kms|desktop|headless] [--script \"<steps>\"] [--connect] [--renderer gpu|software]\n\
         --renderer: what draws a headless run (kms: display-modes.toml `renderer`)\n\
         headless steps: boot, wait:<ms>, shot:<file.png>, or an action (up, down, left, right, ok, back, home, menu, ...)"
    );
    std::process::exit(2);
}

fn main() {
    tvos_ipc::logger::init("shell");
    let mut backend =
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
            "desktop".to_string()
        } else {
            "kms".to_string()
        };
    let mut script = String::new();
    let mut connect = false;
    let mut gpu = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--backend" => backend = args.next().unwrap_or_else(|| usage()),
            "--script" => script = args.next().unwrap_or_else(|| usage()),
            "--connect" => connect = true,
            "--renderer" => {
                gpu = match args.next().as_deref() {
                    Some("gpu") => true,
                    Some("software") => false,
                    _ => usage(),
                }
            }
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }

    match backend.as_str() {
        "headless" => platform::headless::run(&script, connect, gpu),
        "kms" => {
            if let Err(e) = platform::kms::run() {
                log::error!("kms backend: {e}");
                std::process::exit(1);
            }
        }
        "desktop" => run_desktop(),
        _ => usage(),
    }
}

/// Wire the window, the shell state and the timers. Shared by all backends.
pub fn start(
    ui: &AppWindow,
    services: services::Services,
    host: Rc<dyn app::Host>,
    splash: Option<Duration>,
) {
    let store = tvos_settings::Store::open();
    let shell = app::Shell::new(ui, services, host, store);
    SHELL.with(|s| *s.borrow_mut() = Some(shell));
    with_shell(|s| s.sync());

    if let Some(d) = splash {
        slint::Timer::single_shot(d, || {
            with_shell(|s| s.splash_done());
        });
    }
}

thread_local! {
    /// The shell's deadlines (`Shell::tick`): set for the earliest one.
    static TICK: slint::Timer = slint::Timer::default();
}

/// Run `Shell::tick` at `at` (`None`: nothing due).
pub fn arm_tick(at: Option<std::time::Instant>) {
    TICK.with(|t| match at {
        Some(at) => t.start(
            slint::TimerMode::SingleShot,
            at.saturating_duration_since(std::time::Instant::now()),
            || {
                with_shell(|s| s.tick());
            },
        ),
        None => t.stop(),
    });
}

/// Deliver service updates to the UI thread.
pub fn service_sink() -> services::Sink {
    std::sync::Arc::new(|u| {
        let _ = slint::invoke_from_event_loop(move || {
            with_shell(|s| s.update(u));
        });
    })
}

#[cfg(feature = "desktop")]
fn run_desktop() {
    let ui = AppWindow::new().expect("create window");
    start(
        &ui,
        services::Services::start(service_sink()),
        Rc::new(app::NoHost),
        Some(Duration::from_millis(1200)),
    );
    let shortcuts = keys::load_optional_keymap("keyboard");
    let up_shortcuts = shortcuts.clone();
    ui.on_key(move |text, repeat| {
        let ev = keys::desktop_key(&text, repeat, &shortcuts);
        let handled = ev.action.is_some() || ev.text.is_some() || ev.erase || ev.submit;
        with_shell(|s| s.input(ev));
        handled
    });
    ui.on_key_up(move |text| {
        // Only OK's and Home's releases matter (a press or a hold).
        use tvos_ipc::Action;
        let action = keys::desktop_key(&text, false, &up_shortcuts)
            .action
            .filter(|a| matches!(a, Action::Ok | Action::Home));
        if action.is_some() {
            with_shell(|s| {
                s.input(tvos_input::InputEvent {
                    action,
                    release: true,
                    ..Default::default()
                })
            });
        }
        action.is_some()
    });
    ui.run().expect("event loop");
    with_shell(|s| s.flush_settings());
}

#[cfg(not(feature = "desktop"))]
fn run_desktop() {
    log::error!("this build has no desktop backend");
    std::process::exit(2);
}
