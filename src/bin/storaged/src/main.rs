//! `matte-storaged`: `org.matte.storage.v1` (decision 0039) for sandboxed
//! apps with a `storage.shared.media` permission.
//!
//! appd hands it each app's listening socket (`org.matte.service.v1.Attach`
//! on `/run/matte/storaged.varlink`). Apps never see a path: a location and
//! everything under it are opaque handles, valid for that app's run. Every
//! open is `openat2` from the location's root with `RESOLVE_BENEATH` and
//! no symlinks or magic links, so a name, a `..` or a link on a drive can
//! never lead outside it. The fd goes back with the reply.
//!
//! ```text
//! matte-storaged [--control /run/matte/storaged.varlink] [--media /run/media]
//! ```

mod handles;

use handles::Handles;
use std::collections::BTreeMap;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use matte_api::rpc::{self, Fault, Request};
use matte_api::{idl, service, storage, Connection, Empty};

struct App {
    /// A copy of the listening socket: shut down on Detach, which wakes
    /// the accept thread.
    listener: OwnedFd,
    /// Closed on Detach: the accept thread notices and ends.
    stop: Arc<std::sync::atomic::AtomicBool>,
}

struct State {
    media: PathBuf,
    apps: Mutex<BTreeMap<String, App>>,
}

fn fault(name: &str, p: serde_json::Value) -> Fault {
    Fault::new(name, p)
}

/// Serve one app connection.
fn serve_app(st: Arc<State>, app: String, uid: u32, write: bool, s: UnixStream) {
    let mut c = Connection::new(s);
    // The socket is the app's (mode 0600, its uid); check anyway.
    match c.peer() {
        Ok((u, _)) if u == uid || u == 0 => {}
        _ => return,
    }
    let mut handles = match Handles::new(&st.media) {
        Ok(h) => h,
        Err(e) => {
            log::warn!("{app}: {}: {e}", st.media.display());
            return;
        }
    };
    loop {
        let Ok(req) = rpc::recv_request(&mut c) else {
            return;
        };
        if rpc::builtin(
            &mut c,
            &req,
            "storaged",
            &[(storage::INTERFACE, idl::STORAGE)],
        )
        .unwrap_or(true)
        {
            continue;
        }
        let r = handle(&mut handles, &req, write);
        let sent = match r {
            Ok((params, fd)) => {
                let fds: Vec<_> = fd.iter().map(|f| f.as_fd()).collect();
                rpc::reply(&mut c, &params, false, &fds)
            }
            Err(f) => rpc::reply_error(&mut c, &f),
        };
        if sent.is_err() {
            return;
        }
    }
}

fn handle(
    h: &mut Handles,
    req: &Request,
    can_write: bool,
) -> Result<(serde_json::Value, Option<OwnedFd>), Fault> {
    let not_found = |handle: &str| {
        fault(
            storage::ERROR_NOT_FOUND,
            serde_json::json!({ "handle": handle }),
        )
    };
    let denied = || fault(storage::ERROR_PERMISSION_DENIED, serde_json::json!({}));
    let json = |v: &dyn Json| v.json();
    match req.method.as_str() {
        storage::LOCATIONS => {
            let root = h.root_entry();
            Ok((
                json(&storage::LocationsReply {
                    locations: vec![root],
                }),
                None,
            ))
        }
        storage::LIST => {
            let p: storage::List = req.params()?;
            let offset = usize::try_from(p.offset).unwrap_or(0);
            let (entries, truncated) = h
                .list(&p.handle, offset)
                .map_err(|_| not_found(&p.handle))?;
            Ok((json(&storage::ListReply { entries, truncated }), None))
        }
        storage::OPEN => {
            let p: storage::Open = req.params()?;
            if p.write && !can_write {
                return Err(denied());
            }
            let (fd, size) = h
                .open(&p.handle, p.write)
                .map_err(|_| not_found(&p.handle))?;
            Ok((json(&storage::OpenReply { size }), Some(fd)))
        }
        storage::CREATE => {
            let p: storage::Create = req.params()?;
            if !can_write {
                return Err(denied());
            }
            if !handles::valid_name(&p.name) {
                return Err(fault(
                    storage::ERROR_INVALID_NAME,
                    serde_json::json!({ "name": p.name.chars().take(64).collect::<String>() }),
                ));
            }
            match h.create(&p.directory, &p.name) {
                Ok((fd, handle)) => Ok((json(&storage::CreateReply { handle }), Some(fd))),
                Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Err(fault(
                    storage::ERROR_EXISTS,
                    serde_json::json!({ "name": p.name }),
                )),
                Err(e)
                    if e.raw_os_error() == Some(libc::EROFS)
                        || e.raw_os_error() == Some(libc::EACCES) =>
                {
                    Err(denied())
                }
                Err(_) => Err(not_found(&p.directory)),
            }
        }
        m => Err(Fault::method_not_found(m)),
    }
}

/// Object-safe JSON for the replies above.
trait Json {
    fn json(&self) -> serde_json::Value;
}
impl<T: serde::Serialize> Json for T {
    fn json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// appd's control connection: Attach / Detach.
fn serve_control(st: Arc<State>, s: UnixStream) {
    let mut c = Connection::new(s);
    if !matches!(c.peer(), Ok((0, _)))
        && c.peer().map(|p| p.0).ok() != Some(unsafe { libc::getuid() })
    {
        return;
    }
    loop {
        let Ok(mut req) = rpc::recv_request(&mut c) else {
            return;
        };
        if rpc::builtin(
            &mut c,
            &req,
            "storaged",
            &[(service::INTERFACE, idl::SERVICE)],
        )
        .unwrap_or(true)
        {
            continue;
        }
        let r: Result<(), Fault> = match req.method.as_str() {
            service::ATTACH => (|| {
                let p: service::Attach = req.params()?;
                if p.api != "storage" {
                    return Err(fault(
                        service::ERROR_UNKNOWN_API,
                        serde_json::json!({ "api": p.api }),
                    ));
                }
                let fd = req
                    .fds
                    .pop()
                    .ok_or_else(|| Fault::invalid_parameter("`fd`"))?;
                let listener = UnixListener::from(fd);
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let write = p.media == service::Media::Readwrite;
                let uid = u32::try_from(p.uid).map_err(|_| Fault::invalid_parameter("`uid`"))?;
                if let Ok(mut apps) = st.apps.lock() {
                    if let Some(old) = apps.insert(
                        p.app.clone(),
                        App {
                            listener: listener
                                .try_clone()
                                .map_err(|_| Fault::permission_denied())?
                                .into(),
                            stop: stop.clone(),
                        },
                    ) {
                        old.stop.store(true, std::sync::atomic::Ordering::Release);
                        unsafe {
                            libc::shutdown(
                                std::os::fd::AsRawFd::as_raw_fd(&old.listener),
                                libc::SHUT_RDWR,
                            )
                        };
                    }
                }
                let (st2, app) = (st.clone(), p.app.clone());
                std::thread::spawn(move || {
                    for s in listener.incoming() {
                        if stop.load(std::sync::atomic::Ordering::Acquire) {
                            return;
                        }
                        let Ok(s) = s else { return };
                        let (st3, app) = (st2.clone(), app.clone());
                        std::thread::spawn(move || serve_app(st3, app, uid, write, s));
                    }
                });
                log::info!("{}: storage ({:?})", p.app, p.media);
                Ok(())
            })(),
            service::DETACH => (|| {
                let p: service::Detach = req.params()?;
                if let Ok(mut apps) = st.apps.lock() {
                    if let Some(a) = apps.remove(&p.app) {
                        a.stop.store(true, std::sync::atomic::Ordering::Release);
                        unsafe {
                            libc::shutdown(
                                std::os::fd::AsRawFd::as_raw_fd(&a.listener),
                                libc::SHUT_RDWR,
                            )
                        };
                    }
                }
                Ok(())
            })(),
            m => Err(Fault::method_not_found(m)),
        };
        let sent = match r {
            Ok(()) => rpc::reply(&mut c, &Empty {}, false, &[]),
            Err(f) => rpc::reply_error(&mut c, &f),
        };
        if sent.is_err() {
            return;
        }
    }
}

fn main() {
    matte_ipc::logger::init("storaged");
    let mut control = PathBuf::from(matte_api::service_socket("storaged"));
    let mut media = PathBuf::from("/run/media");
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut it = a.iter();
    while let Some(k) = it.next() {
        match k.as_str() {
            "--control" => control = it.next().cloned().unwrap_or_default().into(),
            "--media" => media = it.next().cloned().unwrap_or_default().into(),
            o => {
                eprintln!("matte-storaged: unknown argument {o}");
                std::process::exit(2);
            }
        }
    }
    let _ = std::fs::create_dir_all(&media);
    let st = Arc::new(State {
        media,
        apps: Mutex::new(BTreeMap::new()),
    });
    if let Some(d) = control.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::remove_file(&control);
    let l = match UnixListener::bind(&control) {
        Ok(l) => l,
        Err(e) => {
            log::error!("{}: {e}", control.display());
            std::process::exit(1);
        }
    };
    let _ = std::fs::set_permissions(&control, std::fs::Permissions::from_mode(0o600));
    log::info!("listening on {}", control.display());
    for s in l.incoming().flatten() {
        let st = st.clone();
        std::thread::spawn(move || serve_control(st, s));
    }
}
