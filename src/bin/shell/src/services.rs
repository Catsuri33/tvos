//! Connections to the other Matte processes.
//!
//! Each service gets a background thread that reconnects on its own; updates
//! are delivered to the UI thread through a sink. The shell never blocks on
//! another process.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use matte_ipc::*;

#[derive(Debug, Clone)]
pub enum Update {
    Net(Option<NetStatus>),
    Bt(Option<BtStatus>),
    Audio(Option<AudioStatus>),
    /// Boxed: player statistics are much larger than the other updates.
    Player(Box<PlayerEvent>),
    PlayerConnected(bool),
    Dev(DevEvent),
    /// devd stopped: it sends everything again when it is back.
    DevLost,
    Shell(ShellMessage),
    Cec(Option<CecStatus>),
    /// The remotes, keyboards and controllers the device backend reads.
    InputDevices(Vec<matte_input::InputDevice>),
    /// The game controllers connected changed.
    Pads(Vec<matte_input::PadInfo>),
    /// Controllers' states changed (only while an app has them).
    PadStates(Vec<(u64, matte_input::PadState)>),
    /// Keys and pointer motion an app captures (decision 0069).
    RawInput {
        keys: Vec<matte_input::RawKey>,
        pointer: Vec<matte_input::Pointer>,
    },
    /// An app captures the keyboards, the mice (`org.matte.ui.v1.CaptureInput`).
    CaptureInput {
        generation: u64,
        keyboard: bool,
        mouse: bool,
    },
    /// An app asks a controller to rumble (`org.matte.ui.v1.Rumble`).
    PadRumble {
        generation: u64,
        pad: u64,
        strong: u16,
        weak: u16,
        duration_ms: u32,
    },
    /// A request from the app of run `generation` (decision 0022).
    App {
        generation: u64,
        req: Box<matte_ipc::app::AppRequest>,
    },
    /// A frame from an app, copied out of its surface.
    AppFrame {
        generation: u64,
        frame: slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    },
    /// A frame an app's GPU drew, in its buffer `buffer`; the buffer's
    /// DMA-BUFs the first time it comes (decision 0044).
    AppGpuFrame {
        generation: u64,
        buffer: u32,
        import: Option<std::sync::Arc<crate::app::AppBuffer>>,
    },
    /// An app's process ended: on its own (`ok`) or not (`how`).
    AppExited {
        generation: u64,
        ok: bool,
        how: String,
    },
    /// settings.toml changed (another process wrote it).
    SettingsFile,
    /// appd installed, updated, rolled back or removed an app.
    AppsInstalled,
    /// appd's installs (decision 0060): every one (`all`, connected
    /// again), or those that changed.
    Jobs {
        jobs: Vec<matte_api::appd::Job>,
        all: bool,
    },
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

/// Handle used by the UI thread to talk to services.
#[derive(Clone)]
pub struct Services {
    player_tx: Sender<PlayerCommand>,
}

impl Services {
    pub fn start(sink: Sink) -> Self {
        spawn_subscription(
            "netd",
            NetRequest::Subscribe,
            sink.clone(),
            |r: NetResponse| match r {
                NetResponse::Status(s) => Some(Update::Net(Some(s))),
                _ => None,
            },
            || Some(Update::Net(None)),
        );
        spawn_subscription(
            "btd",
            BtRequest::Subscribe,
            sink.clone(),
            |r: BtResponse| match r {
                BtResponse::Status(s) => Some(Update::Bt(Some(s))),
                _ => None,
            },
            || Some(Update::Bt(None)),
        );
        spawn_subscription(
            "devd",
            DevRequest::Subscribe,
            sink.clone(),
            |ev: DevEvent| Some(Update::Dev(ev)),
            || Some(Update::DevLost),
        );
        spawn_subscription(
            "audiod",
            AudioRequest::Subscribe,
            sink.clone(),
            |r: AudioResponse| match r {
                AudioResponse::Status(s) => Some(Update::Audio(Some(s))),
                _ => None,
            },
            || Some(Update::Audio(None)),
        );
        spawn_subscription(
            "cecd",
            CecRequest::Subscribe,
            sink.clone(),
            |r: CecResponse| match r {
                CecResponse::Status(s) => Some(Update::Cec(Some(s))),
                _ => None,
            },
            || Some(Update::Cec(None)),
        );
        spawn_shell_server(sink.clone());
        watch_settings(sink.clone());
        watch_appd(sink.clone());
        watch_jobs(sink.clone());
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
    pub fn request<Req, Resp>(
        &self,
        service: &'static str,
        req: Req,
        done: impl FnOnce(Result<Resp, String>) + Send + 'static,
    ) where
        Req: serde::Serialize + Send + 'static,
        Resp: serde::de::DeserializeOwned + Send + 'static,
    {
        std::thread::spawn(move || {
            let r = (|| {
                let mut c = Connection::connect(service).map_err(|e| format!("{service}: {e}"))?;
                c.set_read_timeout(Some(Duration::from_secs(3)))
                    .map_err(|e| e.to_string())?;
                c.call::<Req, Resp>(&req)
                    .map_err(|e| format!("{service}: {e}"))
            })();
            done(r);
        });
    }
}

/// Follow a service that pushes its status: subscribe, forward every
/// message, and when the connection drops say so (`lost`) and reconnect:
/// at once if it is still there (it dropped a slow subscriber), else when
/// its socket is made again (it restarted).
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
        .spawn(move || {
            let mut connected = true;
            loop {
                if let Ok(mut c) = Connection::connect_wait(service, None) {
                    connected = true;
                    let mut got = false;
                    if c.send(&subscribe).is_ok() {
                        while let Ok(Some(msg)) = c.recv::<Msg>() {
                            got = true;
                            if let Some(u) = forward(msg) {
                                sink(u);
                            }
                        }
                    }
                    if !got {
                        // Accepted and closed without a word (a build
                        // without subscriptions?): not again at once.
                        log::warn!("{service}: subscription refused; trying again in a second");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
                if connected {
                    connected = false;
                    if let Some(u) = lost() {
                        sink(u);
                    }
                }
            }
        })
        .expect("spawn");
}

/// The Settings app (and anything else) writes settings.toml too: the
/// shell reads it again when it changes.
/// appd's `Changes` (decision 0038): the sandboxed apps on Home follow
/// installs at once. After a lost connection (appd restarted, maybe rolled
/// an update back meanwhile) the apps are read again too.
fn watch_appd(sink: Sink) {
    use matte_api::{appd, rpc, Connection, Empty};
    let _ = std::thread::Builder::new()
        .name("appd changes".into())
        .spawn(move || {
            let mut connected_before = false;
            loop {
                let watch = Connection::connect(std::path::Path::new(matte_api::APPD_SOCKET))
                    .ok()
                    .and_then(|mut c| {
                        rpc::send_call(&mut c, appd::CHANGES, &Empty {}, true, &[]).ok()?;
                        Some(c)
                    });
                if let Some(mut c) = watch {
                    if connected_before {
                        sink(Update::AppsInstalled);
                    }
                    connected_before = true;
                    while let Ok(r) = rpc::recv_reply::<appd::Id>(&mut c) {
                        log::info!("apps: {} changed (appd)", r.parameters.id);
                        sink(Update::AppsInstalled);
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
}

/// appd's `Jobs`: Home shows each install's progress. Connected again
/// after a lost connection, every job comes again.
fn watch_jobs(sink: Sink) {
    use matte_api::{appd, rpc, Connection, Empty};
    let _ = std::thread::Builder::new()
        .name("appd jobs".into())
        .spawn(move || loop {
            let watch = Connection::connect(std::path::Path::new(matte_api::APPD_SOCKET))
                .ok()
                .and_then(|mut c| {
                    rpc::send_call(&mut c, appd::JOBS, &Empty {}, true, &[]).ok()?;
                    Some(c)
                });
            if let Some(mut c) = watch {
                let mut all = true;
                while let Ok(r) = rpc::recv_reply::<appd::JobsReply>(&mut c) {
                    sink(Update::Jobs {
                        jobs: r.parameters.jobs,
                        all,
                    });
                    all = false;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        });
}

fn watch_settings(sink: Sink) {
    let path = matte_settings::data_dir().join("settings.toml");
    if let Err(e) = matte_watch::on_change(&path, move || sink(Update::SettingsFile)) {
        log::warn!(
            "{}: can't watch ({e}): changes made elsewhere show after a restart",
            path.display()
        );
    }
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
                    conn =
                        connect_player(&sink).and_then(|mut c| c.send(&cmd).is_ok().then_some(c));
                    if conn.is_none() {
                        sink(Update::PlayerConnected(false));
                    }
                }
            }
        })
        .expect("spawn");
}
