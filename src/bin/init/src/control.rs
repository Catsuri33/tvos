//! The control socket: status, restarts, power.

use super::*;

/// The services as clients see them, and who follows them. Subscribers
/// are written to by the publisher's own threads, with a bounded queue: a
/// client that stops reading is dropped, it never blocks PID 1.
#[derive(Default)]
pub(super) struct Status {
    pub(super) services: Vec<ServiceStatus>,
    pub(super) publisher: Publisher,
}

pub(super) fn control_server(tx: mpsc::Sender<Control>, status: Arc<Mutex<Status>>) {
    let spawned = std::thread::Builder::new()
        .name("init.sock".into())
        .spawn(move || {
            let server = match Server::bind("init") {
                Ok(s) => s,
                Err(e) => return log::error!("cannot bind init.sock: {e}"),
            };
            let tx = Arc::new(Mutex::new(tx));
            server.serve(move |mut c| {
                let send = |ctl: Control| {
                    let _ = tx.lock().unwrap().send(ctl);
                    unsafe { libc::kill(libc::getpid(), wake_signal()) };
                };
                while let Ok(Some(req)) = c.recv::<InitRequest>() {
                    let resp = match req {
                        InitRequest::Status => InitResponse::Services {
                            services: status.lock().unwrap().services.clone(),
                        },
                        InitRequest::Subscribe => {
                            let s = status.lock().unwrap();
                            s.publisher.subscribe(
                                &c,
                                &InitResponse::Services {
                                    services: s.services.clone(),
                                },
                            );
                            continue;
                        }
                        InitRequest::Restart { service } => {
                            let known = status
                                .lock()
                                .unwrap()
                                .services
                                .iter()
                                .any(|s| s.name == service);
                            if known {
                                send(Control::Restart(service));
                                InitResponse::Ok
                            } else {
                                InitResponse::Error {
                                    message: format!("no service named {service}"),
                                }
                            }
                        }
                        InitRequest::Poweroff => {
                            send(Control::Poweroff);
                            InitResponse::Ok
                        }
                        InitRequest::Reboot => {
                            send(Control::Reboot);
                            InitResponse::Ok
                        }
                        InitRequest::RebootSafe => match crate::safe::request(SafeMode::Asked) {
                            Ok(()) => {
                                log::warn!("safe mode asked for");
                                send(Control::Reboot);
                                InitResponse::Ok
                            }
                            Err(e) => InitResponse::Error {
                                message: format!("can't ask for safe mode: {e}"),
                            },
                        },
                        // Done at the next boot (decision 0054): asked for
                        // here, then the box restarts.
                        InitRequest::Reset { level } => {
                            let data = matte_settings::data_dir();
                            match matte_settings::reset::request(&data, level) {
                                Ok(()) => {
                                    log::warn!("reset ({}) asked for", level.as_str());
                                    send(Control::Reboot);
                                    InitResponse::Ok
                                }
                                Err(e) => InitResponse::Error {
                                    message: format!(
                                        "can't ask for a reset in {}: {e}",
                                        data.display()
                                    ),
                                },
                            }
                        }
                    };
                    if c.send(&resp).is_err() {
                        return;
                    }
                }
            });
        });
    if let Err(e) = spawned {
        log::error!("no thread for init.sock: {e}; status and restart requests are not answered");
    }
}
