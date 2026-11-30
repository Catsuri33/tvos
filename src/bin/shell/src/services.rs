//! Connections to the other TV OS processes.
//!
//! Each service gets a background thread that reconnects on its own; updates
//! are delivered to the UI thread through a sink. The shell never blocks on
//! another process.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use tvos_ipc::*;

#[derive(Debug, Clone)]
pub enum Update {
    Net(Option<NetStatus>),
    Bt(Option<BtStatus>),
    Audio(Option<AudioStatus>),
    Services(Option<Vec<ServiceStatus>>),
    Player(PlayerEvent),
    PlayerConnected(bool),
    Dev(DevEvent),
    Shell(ShellMessage),
    Cec(Option<CecStatus>),
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle used by the UI thread to talk to services.
#[derive(Clone)]
pub struct Services {
    player_tx: Sender<PlayerCommand>,
}

impl Services {
    pub fn start(sink: Sink) -> Self {
        spawn_subscriber(sink.clone());
        spawn_bt(sink.clone());
        spawn_poller(sink.clone());
        spawn_dev(sink.clone());
        spawn_shell_server(sink.clone());
        let (player_tx, player_rx) = mpsc::channel();
        spawn_player(sink, player_rx);
        Self { player_tx }
    }

    /// Services that do nothing (headless screenshots, tests).
    pub fn disconnected() -> Self {
        let (player_tx, _rx) = mpsc::channel();
        Self { player_tx }
    }

    pub fn player(&self, cmd: PlayerCommand) {
        let _ = self.player_tx.send(cmd);
    }

    /// Fire-and-forget request; the reply (or error) goes to `done`.
    pub fn request<Req, Resp>(&self, service: &'static str, req: Req, done: impl FnOnce(Result<Resp, String>) + Send + 'static)
    where
        Req: serde::Serialize + Send + 'static,
        Resp: serde::de::DeserializeOwned + Send + 'static,
    {
        std::thread::spawn(move || {
            let r = (|| {
                let mut c = Connection::connect(service).map_err(|e| format!("{service}: {e}"))?;
                c.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
                c.call::<Req, Resp>(&req).map_err(|e| format!("{service}: {e}"))
            })();
            done(r);
        });
    }
}

fn spawn_subscriber(sink: Sink) {
    std::thread::Builder::new()
        .name("netd".into())
        .spawn(move || loop {
            if let Ok(mut c) = Connection::connect("netd") {
                if c.send(&NetRequest::Subscribe).is_ok() {
                    while let Ok(Some(NetResponse::Status(s))) = c.recv::<NetResponse>() {
                        sink(Update::Net(Some(s)));
                    }
                }
            }
            sink(Update::Net(None));
            std::thread::sleep(Duration::from_secs(2));
        })
        .expect("spawn");
}

fn spawn_bt(sink: Sink) {
    std::thread::Builder::new()
        .name("btd".into())
        .spawn(move || loop {
            if let Ok(mut c) = Connection::connect("btd") {
                if c.send(&BtRequest::Subscribe).is_ok() {
                    while let Ok(Some(BtResponse::Status(s))) = c.recv::<BtResponse>() {
                        sink(Update::Bt(Some(s)));
                    }
                }
            }
            sink(Update::Bt(None));
            std::thread::sleep(Duration::from_secs(2));
        })
        .expect("spawn");
}

fn spawn_poller(sink: Sink) {
    std::thread::Builder::new()
        .name("poll".into())
        .spawn(move || loop {
            let audio = Connection::connect("audiod")
                .and_then(|mut c| c.call::<_, AudioResponse>(&AudioRequest::Status))
                .ok()
                .and_then(|r| match r {
                    AudioResponse::Status(s) => Some(s),
                    _ => None,
                });
            sink(Update::Audio(audio));
            let services = Connection::connect("init")
                .and_then(|mut c| c.call::<_, InitResponse>(&InitRequest::Status))
                .ok()
                .and_then(|r| match r {
                    InitResponse::Services { services } => Some(services),
                    _ => None,
                });
            sink(Update::Services(services));
            let cec = Connection::connect("cecd")
                .and_then(|mut c| c.call::<_, CecResponse>(&CecRequest::Status))
                .ok()
                .and_then(|r| match r {
                    CecResponse::Status(s) => Some(s),
                    _ => None,
                });
            sink(Update::Cec(cec));
            std::thread::sleep(Duration::from_secs(3));
        })
        .expect("spawn");
}

fn spawn_dev(sink: Sink) {
    std::thread::Builder::new()
        .name("devd".into())
        .spawn(move || loop {
            if let Ok(mut c) = Connection::connect("devd") {
                if c.send(&DevRequest::Subscribe).is_ok() {
                    while let Ok(Some(ev)) = c.recv::<DevEvent>() {
                        sink(Update::Dev(ev));
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        })
        .expect("spawn");
}

fn spawn_shell_server(sink: Sink) {
    std::thread::Builder::new()
        .name("shell.sock".into())
        .spawn(move || match Server::bind("shell") {
            Ok(server) => server.serve(move |mut c| {
                while let Ok(Some(msg)) = c.recv::<ShellMessage>() {
                    sink(Update::Shell(msg));
                }
            }),
            Err(e) => log::warn!("cannot bind shell.sock: {e}"),
        })
        .expect("spawn");
}

fn spawn_player(sink: Sink, rx: Receiver<PlayerCommand>) {
    std::thread::Builder::new()
        .name("player".into())
        .spawn(move || {
            let mut conn: Option<Connection> = None;
            for cmd in rx {
                if conn.is_none() {
                    match Connection::connect_retry("player", Duration::from_millis(500)) {
                        Ok(c) => {
                            // Reader thread forwards events until the socket closes.
                            if let Ok(mut reader) = c.try_clone() {
                                let sink = sink.clone();
                                std::thread::spawn(move || {
                                    while let Ok(Some(ev)) = reader.recv::<PlayerEvent>() {
                                        sink(Update::Player(ev));
                                    }
                                    sink(Update::PlayerConnected(false));
                                });
                            }
                            sink(Update::PlayerConnected(true));
                            conn = Some(c);
                        }
                        Err(_) => {
                            sink(Update::PlayerConnected(false));
                            continue;
                        }
                    }
                }
                if let Some(c) = &mut conn {
                    if c.send(&cmd).is_err() {
                        // The player restarted: say it once on a new
                        // connection rather than lose the command.
                        conn = Connection::connect_retry("player", Duration::from_millis(500))
                            .ok()
                            .and_then(|mut c| c.send(&cmd).is_ok().then_some(c));
                        match &mut conn {
                            Some(c) => {
                                if let Ok(mut reader) = c.try_clone() {
                                    let sink = sink.clone();
                                    std::thread::spawn(move || {
                                        while let Ok(Some(ev)) = reader.recv::<PlayerEvent>() {
                                            sink(Update::Player(ev));
                                        }
                                        sink(Update::PlayerConnected(false));
                                    });
                                }
                                sink(Update::PlayerConnected(true));
                            }
                            _ => {
                                conn = None;
                                sink(Update::PlayerConnected(false));
                            }
                        }
                    }
                }
            }
        })
        .expect("spawn");
}
