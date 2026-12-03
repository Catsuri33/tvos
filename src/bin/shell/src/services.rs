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
    /// Boxed: player statistics are much larger than the other updates.
    Player(Box<PlayerEvent>),
    PlayerConnected(bool),
    Dev(DevEvent),
    Shell(ShellMessage),
    Cec(Option<CecStatus>),
    /// The remotes, keyboards and controllers the device backend reads.
    InputDevices(Vec<tvos_input::InputDevice>),
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle used by the UI thread to talk to services.
#[derive(Clone)]
pub struct Services {
    player_tx: Sender<PlayerCommand>,
}

impl Services {
    pub fn start(sink: Sink) -> Self {
        spawn_subscription("netd", NetRequest::Subscribe, sink.clone(), |r: NetResponse| match r {
            NetResponse::Status(s) => Some(Update::Net(Some(s))),
            _ => None,
        }, || Some(Update::Net(None)));
        spawn_subscription("btd", BtRequest::Subscribe, sink.clone(), |r: BtResponse| match r {
            BtResponse::Status(s) => Some(Update::Bt(Some(s))),
            _ => None,
        }, || Some(Update::Bt(None)));
        spawn_subscription("devd", DevRequest::Subscribe, sink.clone(), |ev: DevEvent| Some(Update::Dev(ev)), || None);
        spawn_poller(sink.clone());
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

/// Follow a service that pushes its status: subscribe, forward every
/// message, and when the connection drops say so (`lost`) and reconnect.
fn spawn_subscription<Req, Msg>(
    service: &'static str,
    subscribe: Req,
    sink: Sink,
    forward: impl Fn(Msg) -> Option<Update> + Send + 'static,
    lost: impl Fn() -> Option<Update> + Send + 'static,
) where
    Req: serde::Serialize + Send + 'static,
    Msg: serde::de::DeserializeOwned,
{
    std::thread::Builder::new()
        .name(service.into())
        .spawn(move || loop {
            if let Ok(mut c) = Connection::connect(service) {
                if c.send(&subscribe).is_ok() {
                    while let Ok(Some(msg)) = c.recv::<Msg>() {
                        if let Some(u) = forward(msg) {
                            sink(u);
                        }
                    }
                }
            }
            if let Some(u) = lost() {
                sink(u);
            }
            std::thread::sleep(Duration::from_secs(2));
        })
        .expect("spawn");
}

/// A connection kept open to a service that is only polled. Calls time
/// out, so a hung service shows as unreachable instead of freezing the
/// others, and a broken connection is reopened on the next poll.
struct Polled {
    service: &'static str,
    conn: Option<Connection>,
}

impl Polled {
    fn new(service: &'static str) -> Self {
        Self { service, conn: None }
    }

    fn call<Req: serde::Serialize, Resp: serde::de::DeserializeOwned>(&mut self, req: &Req) -> Option<Resp> {
        if self.conn.is_none() {
            let c = Connection::connect(self.service).ok()?;
            c.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
            self.conn = Some(c);
        }
        let r = self.conn.as_mut()?.call(req);
        if r.is_err() {
            self.conn = None;
        }
        r.ok()
    }
}

/// audiod, init and cecd have no subscription: their status is asked for
/// every 3 s.
fn spawn_poller(sink: Sink) {
    std::thread::Builder::new()
        .name("poll".into())
        .spawn(move || {
            let (mut audiod, mut init, mut cecd) = (Polled::new("audiod"), Polled::new("init"), Polled::new("cecd"));
            loop {
                let audio = match audiod.call(&AudioRequest::Status) {
                    Some(AudioResponse::Status(s)) => Some(s),
                    _ => None,
                };
                sink(Update::Audio(audio));
                let services = match init.call(&InitRequest::Status) {
                    Some(InitResponse::Services { services }) => Some(services),
                    _ => None,
                };
                sink(Update::Services(services));
                let cec = match cecd.call(&CecRequest::Status) {
                    Some(CecResponse::Status(s)) => Some(s),
                    _ => None,
                };
                sink(Update::Cec(cec));
                std::thread::sleep(Duration::from_secs(3));
            }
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

/// Connect to the player, with a thread forwarding its events.
fn connect_player(sink: &Sink) -> Option<Connection> {
    let c = Connection::connect_retry("player", Duration::from_millis(500)).ok()?;
    if let Ok(mut reader) = c.try_clone() {
        let sink = sink.clone();
        std::thread::spawn(move || {
            while let Ok(Some(ev)) = reader.recv::<PlayerEvent>() {
                sink(Update::Player(Box::new(ev)));
            }
            sink(Update::PlayerConnected(false));
        });
    }
    sink(Update::PlayerConnected(true));
    Some(c)
}

/// Commands to the player, over one connection opened on the first one and
/// reopened (with the command sent again) if the player restarted.
fn spawn_player(sink: Sink, rx: Receiver<PlayerCommand>) {
    std::thread::Builder::new()
        .name("player".into())
        .spawn(move || {
            let mut conn: Option<Connection> = None;
            for cmd in rx {
                if conn.as_mut().is_none_or(|c| c.send(&cmd).is_err()) {
                    conn = connect_player(&sink).and_then(|mut c| c.send(&cmd).is_ok().then_some(c));
                    if conn.is_none() {
                        sink(Update::PlayerConnected(false));
                    }
                }
            }
        })
        .expect("spawn");
}
