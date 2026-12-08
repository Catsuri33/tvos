//! `org.tvos.appd.v1` (decision 0039): one thread per connection, root
//! peers only (the shell, the App Store, `tvos-appctl`).

use crate::keys::Keys;
use crate::runner::{self, Runner};
use crate::worker::Worker;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use tvos_api::appd::*;
use tvos_api::rpc::{self, Fault, Request};
use tvos_api::{idl, service, Connection, Empty};
use tvos_app_manifest::Api;
use tvos_appstore::store::{Installed, Store};

pub struct Appd {
    pub store: Mutex<Store>,
    pub keys: Mutex<Keys>,
    pub runner: Arc<Runner>,
    pub worker: Worker,
    /// Peers allowed: root, and appd's own uid (tests run unprivileged).
    pub allowed_uid: u32,
    /// Connections waiting on `Exits`.
    pub exit_watchers: Mutex<Vec<Connection>>,
    /// Connections waiting on `Changes`.
    pub change_watchers: Mutex<Vec<Connection>>,
    /// Ids of system apps (decision 0037: listed, not containerized).
    pub system_apps: Vec<(String, String, String)>,
    /// Where services listen for `org.tvos.service.v1`.
    pub service_dir: std::path::PathBuf,
    pub as_root: bool,
}

fn fault(name: &str, key: &str, value: &str) -> Fault {
    Fault::new(name, serde_json::json!({ key: value }))
}

fn store_fault(e: tvos_appstore::Error) -> Fault {
    use tvos_appstore::Error as E;
    match e {
        E::Trust(t) => fault(ERROR_NOT_VERIFIED, "reason", &t.to_string()),
        e => fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()),
    }
}

impl Appd {
    fn keys_for_install(
        &self,
        reference: &str,
    ) -> impl Fn(&str) -> Result<Vec<tvos_app_trust::PublicKey>, tvos_app_trust::Error> + '_ {
        let reference = reference.to_string();
        move |id: &str| {
            let keys = self
                .keys
                .lock()
                .map_err(|_| tvos_app_trust::Error::NoKey(id.into()))?;
            let repo = if reference.starts_with("oci:") {
                keys.any_listing(id)
            } else {
                keys.repository_for(id, &reference)
            };
            keys.usable(repo.as_deref(), id)
        }
    }

    fn app_info(&self, store: &Store, id: &str) -> Option<App> {
        let rec = store.db.apps.get(id)?;
        let dir = store.app_dir(id).join("versions").join(&rec.current);
        let m = std::fs::read(dir.join(tvos_appstore::store::MANIFEST))
            .ok()
            .and_then(|b| tvos_app_manifest::parse(&b).ok())?;
        let mut versions: Vec<String> = rec.versions.keys().cloned().collect();
        versions.sort_by_key(|v| std::cmp::Reverse(tvos_app_manifest::parse_version(v)));
        let frozen = self.runner.is_running(id);
        Some(App {
            id: id.to_string(),
            version: rec.current.clone(),
            name: m.name.clone(),
            class: Class::Sandboxed,
            permissions: m
                .permissions
                .iter()
                .filter_map(|p| serde_json::to_value(p).ok()?.as_str().map(str::to_string))
                .collect(),
            source: Some(rec.source.clone()),
            versions,
            current: Some(rec.current.clone()),
            running: frozen.is_some(),
            frozen: frozen.unwrap_or(false),
        })
    }

    fn list(&self) -> Result<ListReply, Fault> {
        let store = self.store.lock().map_err(|_| Fault::permission_denied())?;
        let mut apps: Vec<App> = self
            .system_apps
            .iter()
            .map(|(id, name, version)| App {
                id: id.clone(),
                version: version.clone(),
                name: name.clone(),
                class: Class::System,
                permissions: vec![],
                source: None,
                versions: vec![version.clone()],
                current: Some(version.clone()),
                running: false,
                frozen: false,
            })
            .collect();
        for id in store.db.apps.keys() {
            if let Some(a) = self.app_info(&store, id) {
                apps.push(a);
            }
        }
        Ok(ListReply { apps })
    }

    fn inspect(&self, reference: &str) -> Result<InspectReply, Fault> {
        let mut src = tvos_oci::open(reference, &[])
            .map_err(|e| fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()))?;
        let keys = self.keys_for_install(reference);
        let h = tvos_appstore::head::fetch(src.as_mut(), &keys).map_err(store_fault)?;
        Ok(InspectReply {
            app: Inspected {
                manifest: h.manifest.to_json(),
                digest: h.oci_manifest.digest,
                payload_size: h.payload.size as i64,
                key_id: h.verified.key_id,
            },
        })
    }

    fn install(
        &self,
        c: &mut Connection,
        req: &Request,
        reference: &str,
    ) -> Result<InstallReply, Fault> {
        let mut src = tvos_oci::open(reference, &[])
            .map_err(|e| fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()))?;
        let keys = self.keys_for_install(reference);
        let more = req.more;
        let mut progress = |done: u64, total: u64| {
            if more {
                let _ = rpc::reply(
                    c,
                    &InstallReply {
                        app: None,
                        downloaded: Some(done as i64),
                        total: Some(total as i64),
                    },
                    true,
                    &[],
                );
            }
        };
        // One install at a time: the store's lock is held throughout.
        let mut store = self.store.lock().map_err(|_| Fault::permission_denied())?;
        let r = store
            .install(src.as_mut(), &keys, &self.worker, &mut progress)
            .map_err(store_fault)?;
        let id = match &r {
            Installed::New { id, .. }
            | Installed::Updated { id, .. }
            | Installed::Unchanged { id, .. } => id.clone(),
        };
        let repo = {
            let k = self.keys.lock().map_err(|_| Fault::permission_denied())?;
            if reference.starts_with("oci:") {
                k.any_listing(&id)
            } else {
                k.repository_for(&id, reference)
            }
        };
        if let Some(repo) = repo {
            store
                .set_repository(&id, &repo)
                .map_err(|e| fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()))?;
        }
        log::info!("{r:?}");
        let app = self.app_info(&store, &id);
        drop(store);
        if !matches!(r, Installed::Unchanged { .. }) {
            self.notify_change(&id);
        }
        Ok(InstallReply {
            app,
            downloaded: None,
            total: None,
        })
    }

    /// Hand a listening socket to the service of its API.
    fn attach(
        &self,
        id: &str,
        uid: u32,
        api: Api,
        fd: &OwnedFd,
        media: service::Media,
    ) -> Result<(), String> {
        let path = self
            .service_dir
            .join(format!("{}.varlink", service_of(api)));
        let mut c = Connection::connect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        rpc::call::<_, Empty>(
            &mut c,
            service::ATTACH,
            &service::Attach {
                app: id.into(),
                uid: uid as i64,
                api: api.name().into(),
                media,
            },
            &[fd.as_fd()],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    fn launch(self: &Arc<Self>, id: &str) -> Result<(LaunchReply, Vec<OwnedFd>), Fault> {
        let launchable = {
            let mut store = self.store.lock().map_err(|_| Fault::permission_denied())?;
            let repo = store.db.apps.get(id).and_then(|a| a.repository.clone());
            let keys = self.keys.lock().map_err(|_| Fault::permission_denied())?;
            store
                .prepare_launch(id, &|i| keys.usable(repo.as_deref(), i))
                .map_err(|e| match e {
                    tvos_appstore::Error::State(_) => fault(ERROR_NO_SUCH_APP, "id", id),
                    e => fault(ERROR_NOT_VERIFIED, "reason", &e.to_string()),
                })?
        };
        let media = match launchable.manifest.media_access() {
            tvos_app_manifest::Access::None => service::Media::None,
            tvos_app_manifest::Access::Read => service::Media::Read,
            tvos_app_manifest::Access::ReadWrite => service::Media::Readwrite,
        };
        let oom_before = runner::oom_kills();
        let (launched, mut child) = self
            .runner
            .launch(&launchable, self.as_root)
            .map_err(|e| fault(ERROR_UNSUPPORTED, "reason", &e))?;
        // The caller (the shell) serves ui and lifecycle; others go to
        // their services.
        let mut mine = Vec::new();
        let mut apis = Vec::new();
        for (api, fd) in launched.sockets {
            match api {
                Api::Ui | Api::Lifecycle => {
                    apis.push(api.name().to_string());
                    mine.push(fd);
                }
                other => {
                    if let Err(e) = self.attach(id, launchable.uid, other, &fd, media) {
                        log::error!("{id}: {} service: {e}", other.name());
                        let _ = self.runner.stop(id);
                    }
                }
            }
        }
        // The waiter: cleanup, rollback of an update that never said
        // Ready, news for Exits.
        let me = self.clone();
        let wid = id.to_string();
        std::thread::spawn(move || {
            let status = child.wait();
            let unproven = me.runner.still_unproven(&wid);
            me.runner.cleanup(&wid);
            let exit = match status {
                Ok(s) => runner::exit_of(&wid, s, oom_before),
                Err(_) => runner::Exit {
                    id: wid.clone(),
                    code: None,
                    signal: None,
                    oom: false,
                },
            };
            log::info!("{wid} exited: {exit:?}");
            me.detach_services(&wid);
            if unproven {
                me.roll_back(&wid, "it stopped before it was ready");
            }
            me.notify_exit(&exit);
        });
        if launchable.unproven {
            let me = self.clone();
            let wid = id.to_string();
            std::thread::spawn(move || {
                std::thread::sleep(runner::READY_TIMEOUT);
                if me.runner.still_unproven(&wid) {
                    log::warn!(
                        "{wid}: no Ready within {:?}, stopping it",
                        runner::READY_TIMEOUT
                    );
                    // The waiter rolls back when it exits.
                    let _ = me.runner.stop(&wid);
                }
            });
        }
        Ok((
            LaunchReply {
                pid: launched.pid as i64,
                apis,
            },
            mine,
        ))
    }

    fn roll_back(&self, id: &str, why: &str) {
        let done = match self.store.lock() {
            Ok(mut store) => match store.rollback(id) {
                Ok(v) => {
                    log::warn!("{id}: rolled back to {v}: {why}");
                    true
                }
                Err(e) => {
                    log::error!("{id}: can't roll back: {e}");
                    false
                }
            },
            Err(_) => false,
        };
        if done {
            self.notify_change(id);
        }
    }

    /// An app was installed, updated, rolled back or uninstalled.
    pub fn notify_change(&self, id: &str) {
        let reply = Id { id: id.into() };
        if let Ok(mut w) = self.change_watchers.lock() {
            w.retain_mut(|c| rpc::reply(c, &reply, true, &[]).is_ok());
        }
    }

    fn detach_services(&self, id: &str) {
        let path = self
            .service_dir
            .join(format!("{}.varlink", service_of(Api::Storage)));
        if let Ok(mut c) = Connection::connect(&path) {
            let _ = rpc::call::<_, Empty>(
                &mut c,
                service::DETACH,
                &service::Detach { app: id.into() },
                &[],
            );
        }
    }

    fn notify_exit(&self, e: &runner::Exit) {
        let reply = ExitReply {
            id: e.id.clone(),
            code: e.code,
            signal: e.signal,
            oom: e.oom,
        };
        if let Ok(mut w) = self.exit_watchers.lock() {
            w.retain_mut(|c| rpc::reply(c, &reply, true, &[]).is_ok());
        }
    }

    fn ready(&self, id: &str) -> Result<(), Fault> {
        if self.runner.mark_proven(id) {
            let mut store = self.store.lock().map_err(|_| Fault::permission_denied())?;
            store
                .mark_ready(id)
                .map_err(|e| fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()))?;
        }
        Ok(())
    }
}

/// Which service serves an API other than the shell's.
pub fn service_of(api: Api) -> &'static str {
    match api {
        Api::Storage => "storaged",
        Api::Ui | Api::Lifecycle => "shell",
    }
}

fn id_param(req: &Request) -> Result<String, Fault> {
    let p: Id = req.params()?;
    if !tvos_app_manifest::valid_id(&p.id) {
        return Err(fault(ERROR_NO_SUCH_APP, "id", &p.id));
    }
    Ok(p.id)
}

/// Serve one connection until it closes.
pub fn serve(appd: Arc<Appd>, stream: UnixStream) {
    let mut c = Connection::new(stream);
    match c.peer() {
        Ok((uid, _)) if uid == 0 || uid == appd.allowed_uid => {}
        _ => {
            let _ = rpc::reply_error(&mut c, &Fault::permission_denied());
            return;
        }
    }
    loop {
        let req = match rpc::recv_request(&mut c) {
            Ok(r) => r,
            Err(tvos_api::Error::Closed) => return,
            Err(e) => {
                log::warn!("appd client: {e}");
                return;
            }
        };
        if rpc::builtin(&mut c, &req, "appd", &[(INTERFACE, idl::APPD)]).unwrap_or(true) {
            continue;
        }
        let r: Result<(), Fault> = (|| {
            match req.method.as_str() {
                LIST => rpc::reply(&mut c, &appd.list()?, false, &[]),
                INSPECT => {
                    let p: Reference = req.params()?;
                    rpc::reply(&mut c, &appd.inspect(&p.reference)?, false, &[])
                }
                INSTALL => {
                    let p: Reference = req.params()?;
                    let r = appd.install(&mut c, &req, &p.reference)?;
                    rpc::reply(&mut c, &r, false, &[])
                }
                UNINSTALL | CLEAR_DATA | ROLLBACK => {
                    let id = id_param(&req)?;
                    if appd.runner.is_running(&id).is_some() {
                        return Err(fault(ERROR_RUNNING, "id", &id));
                    }
                    let mut store = appd.store.lock().map_err(|_| Fault::permission_denied())?;
                    let err = |e: tvos_appstore::Error| match e {
                        tvos_appstore::Error::State(_) if req.method == ROLLBACK => {
                            fault(ERROR_NOTHING_TO_ROLL_BACK, "id", &id)
                        }
                        tvos_appstore::Error::State(_) => fault(ERROR_NO_SUCH_APP, "id", &id),
                        e => fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()),
                    };
                    match req.method.as_str() {
                        UNINSTALL => {
                            store.remove(&id).map_err(err)?;
                            drop(store);
                            appd.notify_change(&id);
                            rpc::reply(&mut c, &Empty {}, false, &[])
                        }
                        CLEAR_DATA => {
                            store.clear_data(&id).map_err(err)?;
                            rpc::reply(&mut c, &Empty {}, false, &[])
                        }
                        _ => {
                            let v = store.rollback(&id).map_err(err)?;
                            drop(store);
                            appd.notify_change(&id);
                            rpc::reply(&mut c, &VersionReply { version: v }, false, &[])
                        }
                    }
                }
                LAUNCH => {
                    let id = id_param(&req)?;
                    let (reply, fds) = appd.launch(&id)?;
                    let borrowed: Vec<_> = fds.iter().map(|f| f.as_fd()).collect();
                    rpc::reply(&mut c, &reply, false, &borrowed)
                }
                READY => {
                    let id = id_param(&req)?;
                    appd.ready(&id)?;
                    rpc::reply(&mut c, &Empty {}, false, &[])
                }
                STOP | SUSPEND | RESUME => {
                    let id = id_param(&req)?;
                    let r = match req.method.as_str() {
                        STOP => appd.runner.stop(&id),
                        SUSPEND => appd.runner.suspend(&id),
                        _ => appd.runner.resume(&id),
                    };
                    r.map_err(|_| fault(ERROR_NOT_RUNNING, "id", &id))?;
                    rpc::reply(&mut c, &Empty {}, false, &[])
                }
                EXITS | CHANGES => {
                    if !req.more {
                        return Err(Fault::expected_more());
                    }
                    // The connection now belongs to the watchers.
                    let s = c
                        .stream()
                        .try_clone()
                        .map_err(|_| Fault::permission_denied())?;
                    let watchers = if req.method == EXITS {
                        &appd.exit_watchers
                    } else {
                        &appd.change_watchers
                    };
                    if let Ok(mut w) = watchers.lock() {
                        w.push(Connection::new(s));
                    }
                    Ok(())
                }
                SET_REPOSITORY_KEYS => {
                    let p: SetRepositoryKeys = req.params()?;
                    let mut keys = appd.keys.lock().map_err(|_| Fault::permission_denied())?;
                    keys.set(&p.repository, &p.text)
                        .map_err(|e| fault(ERROR_NOT_VERIFIED, "reason", &e))?;
                    rpc::reply(&mut c, &Empty {}, false, &[])
                }
                m => return Err(Fault::method_not_found(m)),
            }
            .map_err(|e| match e {
                tvos_api::Error::Io(e) => fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()),
                e => fault(ERROR_INSTALL_FAILED, "reason", &e.to_string()),
            })
        })();
        if let Err(f) = r {
            if rpc::reply_error(&mut c, &f).is_err() {
                return;
            }
        }
        if (req.method == EXITS || req.method == CHANGES) && req.more {
            // Kept by the watchers; this thread is done with it.
            return;
        }
    }
}
