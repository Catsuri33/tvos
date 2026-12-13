//! `org.matte.update.v1` on /run/matte/update.varlink (root only).

use crate::config::{Config, Paths};
use crate::daemon::{channel_of, status_of, Cmd, Shared};
use crate::slot::Slot;
use matte_api::rpc::{self, Fault};
use matte_api::{idl, update as api, Connection, Empty};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};

pub struct Server {
    pub shared: Arc<Shared>,
    pub cfg: Config,
    pub paths: Paths,
    pub slot: Option<Slot>,
    pub tx: Mutex<mpsc::Sender<Cmd>>,
}

impl Server {
    fn status(&self) -> api::Status {
        status_of(&self.shared, &self.cfg, self.slot)
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.lock().unwrap().send(c);
    }

    fn handle(&self, req: &rpc::Request) -> Result<serde_json::Value, Fault> {
        let json = |v: serde_json::Result<serde_json::Value>| v.unwrap_or_default();
        let busy = || Fault::new(api::ERROR_BUSY, serde_json::json!({}));
        let state = || self.shared.inner.lock().unwrap().state;
        match req.method.as_str() {
            api::GET_STATUS => Ok(json(serde_json::to_value(api::StatusReply {
                status: self.status(),
            }))),
            api::SET_CHANNEL => {
                let p: api::SetChannel = req.params()?;
                let channel = channel_of(p.channel);
                if matches!(state(), api::State::Checking | api::State::Downloading) {
                    return Err(busy());
                }
                self.shared.update(|i| {
                    i.p.channel = channel;
                    // A ready update the new channel wouldn't offer is
                    // dropped; a newer installed system stays (no
                    // downgrade).
                    if i.p.ready.as_ref().is_some_and(|r| !channel.accepts(&r.version)) {
                        i.p.ready = None;
                        i.available = None;
                        i.state = api::State::Idle;
                    }
                });
                let p = self.shared.inner.lock().unwrap().p.clone();
                if let Err(e) = p.save(&self.paths.state) {
                    log::error!("{}: {e}", self.paths.state.display());
                }
                log::info!("channel: {channel}");
                self.send(Cmd::Check);
                Ok(json(serde_json::to_value(Empty {})))
            }
            api::CHECK => {
                if matches!(
                    state(),
                    api::State::Checking | api::State::Downloading | api::State::Trial
                ) {
                    return Err(busy());
                }
                self.send(Cmd::Check);
                Ok(json(serde_json::to_value(Empty {})))
            }
            api::APPLY => {
                self.shared.full_speed.store(true, Ordering::Relaxed);
                match state() {
                    api::State::Downloading | api::State::Ready => {}
                    api::State::Trial => return Err(busy()),
                    _ => self.send(Cmd::Check),
                }
                Ok(json(serde_json::to_value(Empty {})))
            }
            api::REBOOT => {
                if state() != api::State::Ready {
                    return Err(Fault::new(api::ERROR_NOT_READY, serde_json::json!({})));
                }
                self.send(Cmd::Reboot);
                Ok(json(serde_json::to_value(Empty {})))
            }
            m => Err(Fault::method_not_found(m)),
        }
    }

    fn serve(self: Arc<Self>, s: UnixStream) {
        let mut c = Connection::new(s);
        match c.peer() {
            Ok((0, _)) => {}
            Ok((u, _)) if u == unsafe { libc::getuid() } => {}
            _ => return,
        }
        loop {
            let Ok(req) = rpc::recv_request(&mut c) else {
                return;
            };
            if rpc::builtin(&mut c, &req, "updated", &[(api::INTERFACE, idl::UPDATE)])
                .unwrap_or(true)
            {
                continue;
            }
            if req.method == api::MONITOR {
                if !req.more {
                    let _ = rpc::reply_error(&mut c, &Fault::expected_more());
                    continue;
                }
                return self.monitor(c);
            }
            let sent = match self.handle(&req) {
                Ok(v) => rpc::reply(&mut c, &v, false, &[]),
                Err(f) => rpc::reply_error(&mut c, &f),
            };
            if sent.is_err() {
                return;
            }
        }
    }

    /// The status, then again after every change, until the caller goes.
    fn monitor(&self, mut c: Connection) {
        let mut seen = u64::MAX;
        loop {
            let generation = {
                let mut i = self.shared.inner.lock().unwrap();
                while i.generation == seen {
                    let (g, t) = self
                        .shared
                        .changed
                        .wait_timeout(i, std::time::Duration::from_secs(60))
                        .unwrap();
                    i = g;
                    if t.timed_out() {
                        break;
                    }
                }
                i.generation
            };
            if generation == seen {
                // A minute with no change: is the caller still there?
                let mut pfd = libc::pollfd {
                    fd: std::os::fd::AsRawFd::as_raw_fd(c.stream()),
                    events: libc::POLLRDHUP,
                    revents: 0,
                };
                let r = unsafe { libc::poll(&mut pfd, 1, 0) };
                if r != 0 {
                    return;
                }
                continue;
            }
            seen = generation;
            let reply = api::StatusReply {
                status: self.status(),
            };
            if rpc::reply(&mut c, &reply, true, &[]).is_err() {
                return;
            }
        }
    }
}

/// Listen on `path`, mode 0600, and serve each caller on its own thread.
pub fn listen(server: Arc<Server>, path: &Path) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    log::info!("listening on {}", path.display());
    std::thread::Builder::new()
        .name("varlink".into())
        .spawn(move || {
            for s in l.incoming().flatten() {
                let srv = server.clone();
                std::thread::spawn(move || srv.serve(s));
            }
        })?;
    Ok(())
}
