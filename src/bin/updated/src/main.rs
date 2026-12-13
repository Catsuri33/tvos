//! `matte-updated`: system updates (decision 0054).
//!
//! Each box has two systems, A and B (partitions 2 and 3). An update is
//! found in the registry (an OCI index per version, a manifest per board,
//! signed with cosign by the system key), written to the system that isn't
//! running, in the background, and tried at a reboot when the box is idle.
//! The new system is kept once Home has been shown for a minute; if it
//! never is, the next boot is the old system again, and that version is
//! not offered again.
//!
//! ```text
//! matte-updated                         the service
//! matte-updated status                  the service's status, as JSON
//! matte-updated check | apply | reboot  ask the service to
//! matte-updated channel <stable|beta|nightly>
//! matte-updated install <rootfs.squashfs> <kernel> [version]
//!     write the other slot by hand (tests): the service then tries it
//!     at `matte-updated reboot`
//! ```

mod boot;
mod config;
mod daemon;
mod fetch;
mod install;
mod server;
mod slot;
mod state;

use config::{Config, Paths};
use daemon::{Daemon, Shared};
use matte_api::{rpc, update as api, Empty};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

fn main() {
    matte_ipc::logger::init("updated");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => service(),
        ["status"] => call(api::GET_STATUS, &Empty {}),
        ["check"] => call(api::CHECK, &Empty {}),
        ["apply"] => call(api::APPLY, &Empty {}),
        ["reboot"] => call(api::REBOOT, &Empty {}),
        ["channel", c] => match c.parse::<matte_release::Channel>() {
            Ok(ch) => call(
                api::SET_CHANNEL,
                &api::SetChannel {
                    channel: match ch {
                        matte_release::Channel::Stable => api::Channel::Stable,
                        matte_release::Channel::Beta => api::Channel::Beta,
                        matte_release::Channel::Nightly => api::Channel::Nightly,
                    },
                },
            ),
            Err(e) => Err(e),
        },
        ["install", rootfs, kernel] => install_by_hand(rootfs, kernel, None),
        ["install", rootfs, kernel, v] => install_by_hand(rootfs, kernel, Some(v)),
        _ => Err("usage: matte-updated [status | check | apply | reboot | channel <name> | install <rootfs> <kernel> [version]]".into()),
    };
    if let Err(e) = r {
        eprintln!("matte-updated: {e}");
        std::process::exit(1);
    }
}

/// One call to the running service; its reply printed.
fn call<P: serde::Serialize>(method: &str, p: &P) -> Result<(), String> {
    let mut c = matte_api::Connection::connect(api::SOCKET.as_ref())
        .map_err(|e| format!("{}: {e}", api::SOCKET))?;
    let r: rpc::Reply<serde_json::Value> =
        rpc::call(&mut c, method, p, &[]).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&r.parameters).unwrap_or_default()
    );
    Ok(())
}

fn service() -> Result<(), String> {
    let paths = Paths::system();
    let (cfg, mut unsupported) = match Config::load(&paths) {
        Ok(c) => (c, None),
        Err(e) => (
            Config {
                file: Default::default(),
                board: "unknown".into(),
                version: matte_release::Version::parse("0.0.0").unwrap(),
            },
            Some(e),
        ),
    };
    let cmdline = std::fs::read_to_string(&paths.cmdline).unwrap_or_default();
    let boot = match boot::detect(&cfg.board, &cmdline) {
        Ok(b) => {
            log::info!(
                "{} {} on slot {}, {} boot control",
                cfg.board,
                cfg.version,
                b.current(),
                b.name()
            );
            Some(b)
        }
        Err(e) => {
            log::info!("this box can't update itself: {e}");
            unsupported.get_or_insert(e);
            None
        }
    };
    let keys = config::keys(&paths.etc.join("update-keys"));
    if let Err(e) = &keys {
        log::warn!("{e}: no update will install");
    }
    let shared = Shared::new(state::Persisted::load(&paths.state));
    let slot = boot.as_ref().map(|b| b.current());
    let (insecure, credentials) = (cfg.file.insecure.clone(), paths.credentials.clone());
    let mut daemon = Daemon {
        paths: paths.clone(),
        cfg: cfg.clone(),
        boot,
        unsupported: unsupported.clone(),
        shared: shared.clone(),
        slot_device: Box::new(boot::slot_device),
        open: Box::new(move |r| {
            let login = config::login_for(&credentials, r);
            matte_oci::open_with(r, &insecure, login.as_ref()).map_err(|e| e.to_string())
        }),
        restart: Box::new(daemon::restart),
        keys,
        boot_id: state::boot_id(),
    };
    let trial = daemon.startup();
    if let Some(why) = &unsupported {
        let why = why.clone();
        shared.update(|i| {
            i.state = api::State::Failed;
            i.reason = Some(why);
        });
    }
    let (tx, rx) = mpsc::channel();
    let server = Arc::new(server::Server {
        shared: shared.clone(),
        cfg,
        paths: paths.clone(),
        slot,
        tx: Mutex::new(tx),
    });
    server::listen(server, api::SOCKET.as_ref()).map_err(|e| format!("{}: {e}", api::SOCKET))?;
    daemon::follow_tv(shared);
    let run = paths.run.clone();
    let worker = std::thread::Builder::new()
        .name("worker".into())
        .spawn(move || {
            if trial {
                let home = run.join("home-shown");
                daemon.watch_trial(
                    |t| matte_watch::wait_for(&home, Some(t)),
                    daemon::shell_restarts,
                    daemon::TRIAL_SETTLE,
                );
            }
            daemon.run(rx);
        })
        .map_err(|e| e.to_string())?;
    let _ = worker.join();
    Ok(())
}

/// Write the other slot from local files and make it the ready update;
/// the service is restarted to pick it up.
fn install_by_hand(rootfs: &str, kernel: &str, version: Option<&str>) -> Result<(), String> {
    let paths = Paths::system();
    let cfg = Config::load(&paths)?;
    let cmdline = std::fs::read_to_string(&paths.cmdline).unwrap_or_default();
    let mut b = boot::detect(&cfg.board, &cmdline)?;
    let target = b.current().other();
    let version = match version {
        Some(v) => matte_release::Version::parse(v).ok_or(format!("{v:?} is not a version"))?,
        None => cfg.version.clone(),
    };
    let dev = boot::slot_device(target)?;
    eprintln!("writing {rootfs} to slot {target} ({})", dev.display());
    let mut pace = |_: usize| true;
    install::write_rootfs_file(rootfs.as_ref(), &dev, &mut pace)?;
    let k = std::fs::read(kernel).map_err(|e| format!("{kernel}: {e}"))?;
    b.install_kernel(target, &k)?;
    let mut p = state::Persisted::load(&paths.state);
    p.ready = Some(state::Release {
        version,
        slot: target,
    });
    p.trial = None;
    p.save(&paths.state).map_err(|e| e.to_string())?;
    let mut c = matte_ipc::Connection::connect("init").map_err(|e| format!("init: {e}"))?;
    c.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let _ = c.call::<_, matte_ipc::InitResponse>(&matte_ipc::InitRequest::Restart {
        service: "updated".into(),
    });
    eprintln!("slot {target} is ready: `matte-updated reboot` tries it");
    Ok(())
}

#[cfg(test)]
mod tests;
