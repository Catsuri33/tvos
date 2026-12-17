//! matte-bridged: the debug bridge's box side (decision 0065), in
//! development builds only.
//!
//! While `debug_bridge` is on in settings.toml it listens on
//! `debug_bridge_port` (TCP, IPv4 and IPv6). A computer connects with
//! matte-bridge; one it doesn't know is shown on the TV (the shell's
//! dialog, through `BridgeStatus::asking`) and gets a root shell only if
//! the viewer allows it. "Always allow" keeps its key in
//! /data/bridge/computers.toml. Turning the setting off closes the port
//! and ends every shell.
//!
//! The box's own key is /data/bridge/key (made the first time); a
//! computer remembers it and refuses a box at that address whose key
//! changed.

mod child;
mod session;
mod state;

use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::Duration;

use matte_bridge::keys::Identity;
use matte_bridge::tunnel::{poll, pollfd};
use matte_ipc::{BridgeRequest, BridgeResponse, Server};
use state::Shared;

fn main() {
    matte_ipc::logger::init("bridged");
    let dir = std::env::var_os("MATTE_BRIDGE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| matte_settings::data_dir().join("bridge"));
    let id = match Identity::load_or_create(&dir.join("key")) {
        Ok(id) => id,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(1);
        }
    };
    let config = match matte_bridge::tls::server_config(&id) {
        Ok(c) => c,
        Err(e) => {
            log::error!("TLS: {e}");
            std::process::exit(1);
        }
    };
    log::info!(
        "key {}",
        matte_bridge::keys::short(&id.fingerprint())
    );
    let shared = Shared::new(dir, id.fingerprint());

    let store = std::sync::Mutex::new(matte_settings::Store::open());
    let settings_path = store.lock().unwrap().path().to_path_buf();
    let apply = {
        let shared = shared.clone();
        let config = config.clone();
        move || {
            let (enabled, port) = {
                let mut st = store.lock().unwrap();
                st.refresh();
                (st.get().debug_bridge, st.get().debug_bridge_port)
            };
            apply(&shared, &config, enabled, port);
        }
    };
    apply();
    if let Err(e) = matte_watch::on_change(&settings_path, apply) {
        log::warn!(
            "{}: can't watch ({e}): the setting applies at the next start",
            settings_path.display()
        );
    }

    let server = match Server::bind("bridged") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    server.serve(move |mut c| {
        while let Ok(Some(req)) = c.recv::<BridgeRequest>() {
            let resp = match req {
                BridgeRequest::Status => BridgeResponse::Status(shared.lock().status()),
                BridgeRequest::Subscribe => {
                    let s = shared.lock();
                    shared
                        .publisher
                        .subscribe(&c, &BridgeResponse::Status(s.status()));
                    continue;
                }
                BridgeRequest::Answer {
                    id,
                    allow,
                    remember,
                } => {
                    let mut s = shared.lock();
                    match s.asking.as_mut().filter(|a| a.ask.id == id) {
                        Some(a) => {
                            a.answer = Some((allow, remember));
                            BridgeResponse::Ok
                        }
                        None => BridgeResponse::Error {
                            message: "that computer isn't waiting anymore".into(),
                        },
                    }
                }
                BridgeRequest::Forget { fingerprint } => {
                    let mut s = shared.lock();
                    if s.forget(&fingerprint) {
                        shared.publish(&s);
                        BridgeResponse::Ok
                    } else {
                        BridgeResponse::Error {
                            message: "no such computer".into(),
                        }
                    }
                }
            };
            if c.send(&resp).is_err() {
                return;
            }
        }
    });
}

/// The setting as read: listen on `port`, or not at all.
fn apply(shared: &Arc<Shared>, config: &Arc<rustls::ServerConfig>, enabled: bool, port: u16) {
    let mut s = shared.lock();
    if s.enabled == enabled && s.port == port && (s.listening || !enabled) {
        return;
    }
    s.enabled = enabled;
    s.port = port;
    s.listen_gen += 1;
    s.listening = false;
    s.error = None;
    if !enabled {
        log::info!("off");
        s.stop_all();
        shared.publish(&s);
        return;
    }
    match bind(port) {
        Ok(l) => {
            log::info!("listening on port {port}");
            s.listening = true;
            let gen = s.listen_gen;
            let shared = shared.clone();
            let config = config.clone();
            std::thread::Builder::new()
                .name("listen".into())
                .spawn(move || listen(shared, config, l, gen))
                .expect("spawn");
        }
        Err(e) => {
            log::warn!("port {port}: {e}");
            s.error = Some(format!("Port {port} can't be used ({e})."));
        }
    }
    shared.publish(&s);
}

/// Both IPv6 and IPv4 where the box has IPv6 (`[::]` takes both), else
/// IPv4 alone.
fn bind(port: u16) -> std::io::Result<TcpListener> {
    let l = TcpListener::bind(("::", port)).or_else(|_| TcpListener::bind(("0.0.0.0", port)))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

/// Accept computers until the setting changes (`gen` is no longer the
/// one in effect): each gets a thread of its own.
fn listen(shared: Arc<Shared>, config: Arc<rustls::ServerConfig>, l: TcpListener, gen: u64) {
    loop {
        if shared.lock().listen_gen != gen {
            return;
        }
        let mut fds = [pollfd(l.as_raw_fd(), libc::POLLIN)];
        let _ = poll(&mut fds, Duration::from_millis(250));
        match l.accept() {
            Ok((sock, peer)) => {
                let _ = sock.set_nonblocking(false);
                let shared = shared.clone();
                let config = config.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("session {peer}"))
                    .spawn(move || {
                        if let Err(e) = session::run(shared, config, sock) {
                            log::info!("{peer}: {e}");
                        }
                    });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => {
                log::warn!("accept: {e}");
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}
