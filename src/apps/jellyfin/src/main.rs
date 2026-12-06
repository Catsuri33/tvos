//! Jellyfin: the films and shows of a Jellyfin server, played with the
//! system player. A system app (decisions 0022 and 0024).
//!
//! `nav` moves the focus, `api` talks to the server and `session` keeps it
//! and the access token in the app's data folder. Every request runs on a
//! worker thread; answers to a question that is no longer asked (another
//! user, another page) are dropped. While a title from the server plays,
//! the shell says where it is (`PlaybackProgress`, `PlaybackEnded`) and the
//! app tells the server, in order, from a thread of its own.

mod api;
mod demo;
mod nav;
mod next_up;
mod playing;
mod session;

slint::include_modules!();

use api::{Api, Item, Items, Kind, PublicUser, Report, Server, Session, User};
use nav::{
    Counts, Effect, Nav, Place, Step, COLUMNS, SECTIONS, SECTION_ACCOUNT, SECTION_FILMS,
    SECTION_SEARCH, SECTION_SHOWS,
};
use slint::{ComponentHandle, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tvos_app::{
    Action, App, Event, PlayRequest, PlaybackProgress, PlaybackResult, TextLayout, TextRequest,
    Tone,
};
use tvos_http::{Client, Error};

/// Geometry of ui/screen.slint: list rows and poster rows, and how much
/// shows above and below.
const ROW: f32 = 96.0;
const POSTER_ROW: f32 = 452.0;
const LIST_TOP: [f32; 4] = [370.0, 170.0, 430.0, 370.0];
/// Under the search bar.
const SEARCH_LIST_TOP: f32 = 280.0;
/// Under a code.
const CODE_LIST_TOP: f32 = 700.0;
const SETUP_ROW: f32 = 120.0;
/// Posters are kept at the size they are drawn at.
const POSTER: (u32, u32) = (320, 480);
/// About 460 kB each.
const POSTERS_KEPT: usize = 80;
/// Posters asked for and not loaded yet, newest first; more are forgotten
/// (asked again if they come back on screen).
const POSTERS_QUEUED: usize = 40;
const POSTER_WORKERS: usize = 3;
/// Memory one picture may take while decoding.
const MAX_DECODE_BYTES: u64 = 48 << 20;
/// How often the server is asked whether the code was entered, and how long.
const CODE_POLL: Duration = Duration::from_secs(2);
/// How long after playback stops Next up is fetched again: the server
/// first hears where it stopped.
const NEXT_UP_AFTER_PLAYBACK: Duration = Duration::from_secs(3);
const CODE_LIFE: Duration = Duration::from_secs(600);
/// Longest address, user name or password typed for a server.
const MAX_TYPED: u32 = 128;
/// How long a stopped app waits for the server to hear where playback
/// stopped, within the second it has to exit.
const STOP_WAIT: Duration = Duration::from_millis(800);

/// Films or shows, loaded a page at a time.
#[derive(Default)]
struct Library {
    items: Vec<Item>,
    /// Where the next page starts; None before the first.
    next: Option<usize>,
    total: usize,
    loading: bool,
    error: Option<String>,
}

/// A film, show, season or episode opened over the library.
struct Page {
    item: Item,
    /// The show a season is of.
    series: String,
    children: Vec<Item>,
    loading: bool,
    error: Option<String>,
}

impl Page {
    fn playable(&self) -> bool {
        matches!(self.item.kind, Kind::Movie | Kind::Episode)
    }
}

struct PosterJob {
    epoch: u64,
    api: Api,
    id: String,
}

type PosterQueue = Arc<(Mutex<Vec<PosterJob>>, Condvar)>;

/// A title of the server being played.
struct Playing {
    api: Api,
    id: String,
    /// What the player was asked to open: the shell's news about it says.
    url: String,
    /// Names this playback to the server.
    session: String,
    started: bool,
    /// Where it resumes, until the player is there: a position reported
    /// before that would lose the place.
    resume_ms: Option<u64>,
}

struct Told {
    api: Api,
    what: Report,
    id: String,
    session: String,
    position_ms: u64,
    paused: bool,
}

/// What the system keyboard is open for.
enum Typing {
    Server,
    User,
    Password {
        user: String,
    },
    /// The name of a film or a show to find.
    Search,
}

/// What is over the app's pages, the last one in front.
enum Over {
    Servers,
    /// A server to add, the one in use untouched until it answers.
    Add,
    /// Something that can't be undone, asked first.
    Ask(Question),
    Code(Code),
}

/// The questions asked before doing what can't be undone. The app draws
/// them itself, as a list over what it shows, Cancel first and focused.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Question {
    SignOut,
    Remove,
}

/// A code on screen. Dropping it stops the thread that waits for it.
struct Code {
    text: String,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Code {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// A row of a list.
#[derive(Default)]
struct Row {
    label: String,
    value: String,
    description: String,
    icon: &'static str,
    /// As `ListRow`'s: 3 for what can't be undone.
    tone: i32,
    open: Open,
}

/// What OK does on a row of the setup.
#[derive(Default, Clone)]
enum Open {
    #[default]
    Nothing,
    /// Ask the server for its users again.
    Retry,
    Address,
    Connect(String),
    User(PublicUser),
    Code,
    Name,
    Servers,
    /// Use this one of the others.
    Switch(usize),
    Add,
    Remove,
    /// Yes to the question in front.
    Yes(Question),
    Close,
}

struct Jellyfin {
    app: App,
    ui: slint::Weak<JellyfinWindow>,
    nav: Nav,
    path: PathBuf,
    session: Session,
    http: Client,
    /// Bumped when the server, the user or what is open changes: answers
    /// to older requests are dropped.
    epoch: u64,
    /// A request of the setup is in flight.
    busy: bool,
    error: Option<String>,
    users: Vec<PublicUser>,
    /// They couldn't be loaded.
    users_failed: bool,
    /// What was searched, the films and the shows, as the sections are.
    libraries: [Library; 3],
    /// What is searched; empty before the first search.
    query: String,
    /// Counts the searches: answers to an older one are dropped.
    searches: u64,
    pages: Vec<Page>,
    posters: HashMap<String, Option<slint::Image>>,
    /// Their ids, oldest used first.
    poster_order: VecDeque<String>,
    queue: Option<PosterQueue>,
    scroll: f32,
    /// The user name and address last typed, to correct rather than type
    /// again.
    typed_user: String,
    typed_server: String,
    /// The server offers sign-in with a code.
    codes: bool,
    over: Vec<Over>,
    /// Counts the addresses tried: the answer of an older one is dropped.
    attempt: u64,
    /// The text field open, and its request's id.
    typing: Option<(u32, Typing)>,
    /// On screen: not under the player or the system keyboard.
    visible: bool,
    playing: Option<Playing>,
    /// A title was chosen and its details are on their way: a second OK
    /// doesn't start it twice.
    starting: bool,
    tell: Option<(Sender<Told>, JoinHandle<()>)>,
    m_tiles: Rc<VecModel<PosterTile>>,
    m_rows: Rc<VecModel<SettingRow>>,
}

thread_local! {
    static JELLYFIN: RefCell<Option<Jellyfin>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Jellyfin)) {
    JELLYFIN.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            f(s);
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
fn later(f: impl FnOnce(&mut Jellyfin) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

fn update_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    for (i, item) in items.iter().enumerate() {
        if i < model.row_count() {
            if model.row_data(i).as_ref() != Some(item) {
                model.set_row_data(i, item.clone());
            }
        } else {
            model.push(item.clone());
        }
    }
    while model.row_count() > items.len() {
        model.remove(model.row_count() - 1);
    }
}

fn main() {
    let app = match tvos_app::start() {
        Ok(a) => a,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(2);
        }
    };
    let ui = JellyfinWindow::new().expect("window");
    ui.set_reduce_motion(app.preferences().reduce_motion);
    ui.set_logo(logo());
    let icons = ui.global::<Icons>();
    let sections: Vec<NavEntry> = SECTIONS
        .iter()
        .zip([
            icons.get_search(),
            icons.get_film(),
            icons.get_tv(),
            icons.get_info(),
        ])
        .map(|(l, icon)| NavEntry {
            label: (*l).into(),
            icon,
        })
        .collect();
    ui.set_sections(ModelRc::new(VecModel::from(sections)));
    let m_tiles = Rc::new(VecModel::default());
    let m_rows = Rc::new(VecModel::default());
    ui.set_tiles(ModelRc::from(m_tiles.clone()));
    ui.set_rows(ModelRc::from(m_rows.clone()));
    let path = app.data_dir().join("jellyfin.json");
    let jellyfin = Jellyfin {
        app: app.clone(),
        ui: ui.as_weak(),
        nav: Nav::default(),
        session: Session::load(&path),
        path,
        http: Client::default(),
        epoch: 0,
        busy: false,
        error: None,
        users: Vec::new(),
        users_failed: false,
        libraries: Default::default(),
        query: String::new(),
        searches: 0,
        pages: Vec::new(),
        posters: HashMap::new(),
        poster_order: VecDeque::new(),
        queue: None,
        scroll: 0.0,
        typed_user: String::new(),
        typed_server: String::new(),
        codes: false,
        over: Vec::new(),
        attempt: 0,
        typing: None,
        visible: true,
        playing: None,
        starting: false,
        tell: None,
        m_tiles,
        m_rows,
    };
    JELLYFIN.with(|s| *s.borrow_mut() = Some(jellyfin));
    app.on_event(|e| with(|j| j.event(e)));
    if tvos_app::headless() {
        // A made-up server for screenshots: never a real one.
        app.on_script_step(|step| {
            let mut known = false;
            with(|j| known = demo::step(j, step));
            known
        });
    }
    ui.show().expect("show");
    if let Err(e) = app.run() {
        log::error!("{e}");
    }
}

/// Jellyfin's logo, built into the program (assets/apps/README.md).
fn logo() -> slint::Image {
    match image::load_from_memory(include_bytes!("../ui/jellyfin.png")) {
        Ok(i) => {
            let i = i.into_rgba8();
            slint::Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
                i.as_raw(),
                i.width(),
                i.height(),
            ))
        }
        Err(e) => {
            log::error!("the built-in logo is damaged: {e}");
            slint::Image::default()
        }
    }
}

/// What to check when a certificate is refused. Never plain HTTP: the
/// password would go in the clear.
const CERTIFICATE: &str = "Check this device's date and time, and the server's certificate.";

/// What went wrong, for the viewer.
fn explain(e: &Error) -> String {
    match e {
        Error::Status(401 | 403) => "The server refused access. Sign in again.".into(),
        Error::Status(s) => format!("The server answered with error {s}."),
        Error::Certificate => format!("The server's certificate isn't accepted. {CERTIFICATE}"),
        Error::Network(m) => format!("The server can't be reached: {m}."),
        Error::TooLarge => "The server's answer is too large.".into(),
    }
}

/// "1:02:03" or "2:03".
fn fmt_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// No server to use at the address typed.
fn not_found(typed: &str, e: &Error) -> String {
    if *e == Error::Certificate {
        return format!("{typed} answers, but its certificate isn't accepted. {CERTIFICATE}");
    }
    let why = match e {
        Error::Network(_) => "Check the address, and that the server is on.".to_string(),
        e => format!("{e}."),
    };
    let local = api::candidates(typed).len() > 1 || typed.to_ascii_lowercase().starts_with("http");
    let http = if local {
        ""
    } else {
        " If it has no HTTPS, type http:// first."
    };
    format!("No Jellyfin server answers at {typed}. {why}{http}")
}

fn minutes(ms: u64) -> String {
    let m = (ms + 30_000) / 60_000;
    if m >= 60 {
        format!("{} h {:02} min", m / 60, m % 60)
    } else {
        format!("{} min", m.max(1))
    }
}

fn plural(n: u32, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// "S1 · E2 · Name" of an episode, else its name.
fn full_name(i: &Item) -> String {
    match (i.kind, i.parent_index_number, i.index_number) {
        (Kind::Episode, Some(s), Some(e)) => format!("S{s} · E{e} · {}", i.name),
        _ => i.name.clone(),
    }
}

/// "2019 · 1 h 32 min · PG".
fn details(i: &Item) -> String {
    let mut d = Vec::new();
    if i.kind == Kind::Episode && !i.series_name.is_empty() {
        d.push(i.series_name.clone());
    }
    d.extend(i.production_year.map(|y| y.to_string()));
    if matches!(i.kind, Kind::Movie | Kind::Episode) {
        d.extend(i.runtime_ms().map(minutes));
    }
    d.extend(i.official_rating.clone().filter(|r| !r.is_empty()));
    if let Some(n) = i.unplayed().filter(|n| *n > 0) {
        d.push(format!("{} to watch", plural(n, "episode")));
    }
    if i.played() {
        d.push("Watched".into());
    }
    d.join(" · ")
}

/// Decode a poster and scale it to fill its frame, cropped in the middle.
fn decode_poster(data: &[u8]) -> Result<SharedPixelBuffer<Rgb8Pixel>, String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    r.limits(limits);
    let img = r.decode().map_err(|e| e.to_string())?;
    // Cropped first: scaling a very long picture whole would take far more
    // memory than decoding it.
    let (w, h) = (img.width().max(1), img.height().max(1));
    let cw = w.min((h * POSTER.0 / POSTER.1).max(1));
    let ch = h.min((w * POSTER.1 / POSTER.0).max(1));
    let img = img.crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch);
    let img = img
        .resize_exact(POSTER.0, POSTER.1, image::imageops::FilterType::Triangle)
        .into_rgb8();
    Ok(SharedPixelBuffer::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    ))
}

fn poster_worker(q: PosterQueue) {
    loop {
        let job = {
            let mut g = q.0.lock().unwrap();
            loop {
                match g.pop() {
                    Some(j) => break j,
                    None => g = q.1.wait(g).unwrap(),
                }
            }
        };
        let r = job
            .api
            .poster(&job.id, POSTER.0, POSTER.1)
            .map_err(|e| e.to_string())
            .and_then(|b| decode_poster(&b));
        if let Err(e) = &r {
            log::info!("jellyfin: poster {}: {e}", job.id);
        }
        later(move |j| {
            if j.epoch == job.epoch {
                if let (Some(slot), Ok(b)) = (j.posters.get_mut(&job.id), r) {
                    *slot = Some(slint::Image::from_rgb8(b));
                }
            }
        });
    }
}

/// What is watched, told to the server in order on a thread of its own.
fn teller() -> Option<(Sender<Told>, JoinHandle<()>)> {
    let (tx, rx) = std::sync::mpsc::channel::<Told>();
    let spawned = std::thread::Builder::new()
        .name("jellyfin".into())
        .spawn(move || {
            for t in rx {
                let tell = || {
                    t.api
                        .report(t.what, &t.id, &t.session, t.position_ms, t.paused)
                };
                let mut r = tell();
                if r.is_err() && t.what == Report::Stopped {
                    // The one that keeps the place: try again.
                    std::thread::sleep(Duration::from_secs(2));
                    r = tell();
                }
                match r {
                    Ok(()) => log::info!("jellyfin: told {:?} at {} ms", t.what, t.position_ms),
                    Err(e) => log::warn!("jellyfin: can't tell the server {:?}: {e}", t.what),
                }
                if t.what == Report::Stopped {
                    // Its place, as the server has it now.
                    if let Ok(item) = t.api.item(&t.id) {
                        later(move |j| {
                            // Ids of another server may be the same.
                            if j.api().is_some_and(|a| a.same_session(&t.api)) {
                                j.item_changed(item);
                            }
                        });
                    }
                }
            }
        });
    match spawned {
        Ok(h) => Some((tx, h)),
        Err(e) => {
            log::error!("jellyfin: {e}");
            None
        }
    }
}

impl Jellyfin {
    fn api(&self) -> Option<Api> {
        let s = self.session.server.as_ref()?;
        Some(Api::new(
            self.http.clone(),
            &s.url,
            &self.session.device_id,
            self.session.user.clone(),
        ))
    }

    fn place(&self) -> Place {
        if !self.over.is_empty() {
            Place::Over
        } else if self.session.server.is_none() || self.session.user.is_none() {
            Place::Setup
        } else if self.pages.is_empty() {
            Place::Library
        } else {
            Place::Page
        }
    }

    fn code(&self) -> Option<&Code> {
        match self.over.last() {
            Some(Over::Code(c)) => Some(c),
            _ => None,
        }
    }

    /// An address is asked for: the first server, or one to add.
    fn addressing(&self) -> bool {
        match self.over.last() {
            Some(o) => matches!(o, Over::Add),
            None => self.session.server.is_none(),
        }
    }

    /// Nothing of the last server or user is shown any more.
    fn forget(&mut self) {
        self.epoch += 1;
        self.busy = false;
        // A title's details asked for before are dropped with the rest.
        self.starting = false;
        self.error = None;
        self.users.clear();
        self.users_failed = false;
        self.codes = false;
        self.over.clear();
        self.attempt += 1;
        self.libraries = Default::default();
        self.query.clear();
        self.pages.clear();
        self.posters.clear();
        self.poster_order.clear();
        self.scroll = 0.0;
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Open(uri) => {
                self.launched();
                // A card of Home's Next up row: play that episode.
                if let Some(id) = uri.as_deref().and_then(next_up::item_of) {
                    self.play_id(id.to_string());
                }
            }
            Event::Action { action, .. } => self.action(action),
            Event::Preferences(p) => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_reduce_motion(p.reduce_motion);
                }
            }
            Event::TextEntered { id, text } => match self.typing.take() {
                Some((asked, what)) if asked == id => {
                    if let Some(text) = text {
                        self.typed(what, text);
                    }
                }
                other => self.typing = other,
            },
            Event::PlaybackProgress(p) => self.progress(p),
            Event::PlaybackEnded(r) => self.ended(r),
            Event::Stop => self.stopping(),
            Event::Visible(v) => self.visible = v,
            Event::System(_) => {}
        }
    }

    fn action(&mut self, action: Action) {
        let c = self.counts();
        for step in self.nav.handle(action, &c) {
            match step {
                Step::Moved => {}
                Step::Exit => self.app.close(),
                Step::Do(e) => self.effect(e),
            }
        }
        self.reconcile();
    }

    // -------------------------------------------------------- requests ----

    /// Run `ask` on a worker thread and hand its answer to `then`, unless
    /// the viewer has moved on meanwhile.
    fn ask<T: Send + 'static>(
        &mut self,
        ask: impl FnOnce(Api) -> Result<T, Error> + Send + 'static,
        then: impl FnOnce(&mut Jellyfin, Result<T, Error>) + Send + 'static,
    ) {
        let Some(api) = self.api() else { return };
        if tvos_app::headless() {
            // Screenshots and tests never reach a server: the script's
            // made-up data stands in (`demo`).
            log::info!("jellyfin: headless, no request to {}", api.url);
            return;
        }
        let epoch = self.epoch;
        let signed_in = self.session.user.is_some();
        std::thread::spawn(move || {
            let r = ask(api);
            later(move |j| {
                if j.epoch != epoch {
                    return;
                }
                if signed_in && matches!(r, Err(Error::Status(401))) {
                    j.signed_out("Jellyfin: the server signed you out. Sign in again.", true);
                } else {
                    then(j, r);
                }
            });
        });
    }

    fn save(&mut self) {
        if let Err(e) = self.session.save(&self.path) {
            log::error!("jellyfin: can't save {}: {e}", self.path.display());
            self.app.notify(
                "Jellyfin couldn't save your sign-in. Try again.",
                Tone::Warning,
            );
        }
    }

    /// The app has started: a fresh look at the server.
    fn launched(&mut self) {
        self.epoch += 1;
        self.busy = false;
        // A title's details asked for before are dropped with the rest.
        self.starting = false;
        self.error = None;
        self.over.clear();
        self.attempt += 1;
        self.pages.clear();
        self.scroll = 0.0;
        self.libraries = Default::default();
        self.query.clear();
        self.nav.launch();
        match self.place() {
            Place::Setup if self.session.server.is_some() => self.load_users(),
            Place::Setup => {}
            _ => {
                self.load_section();
                self.refresh_next_up();
            }
        }
    }

    fn load_users(&mut self) {
        self.busy = true;
        self.error = None;
        self.ask(
            |api| {
                api.public_users()
                    .map(|u| (u, api.quick_connect_enabled().unwrap_or(false)))
            },
            |j, r| {
                j.busy = false;
                j.users_failed = r.is_err();
                match r {
                    Ok((u, codes)) => (j.users, j.codes) = (u, codes),
                    Err(e) => j.error = Some(explain(&e)),
                }
            },
        );
    }

    /// The first page of the section in front, or the next one when focus
    /// nears the end of what is loaded.
    fn load_section(&mut self) {
        let section = self.nav.section;
        let item = self.nav.item;
        let query = (section == SECTION_SEARCH).then(|| self.query.clone());
        if query.as_ref().is_some_and(String::is_empty) {
            return;
        }
        let search = self.searches;
        let Some(l) = self.libraries.get_mut(section) else {
            return;
        };
        let start = l.next.unwrap_or(0);
        if l.loading || l.error.is_some() || l.next.is_some_and(|n| n >= l.total) {
            return;
        }
        if l.next.is_some() && item + 4 * COLUMNS < l.items.len() {
            return;
        }
        l.loading = true;
        let kind = if section == SECTION_SHOWS {
            Kind::Series
        } else {
            Kind::Movie
        };
        self.ask(
            move |api| match query {
                Some(q) => api.search(&q, start),
                None => api.library(kind, start),
            },
            move |j, r| {
                if section == SECTION_SEARCH && j.searches != search {
                    return;
                }
                let l = &mut j.libraries[section];
                l.loading = false;
                match r {
                    Ok(Items {
                        items,
                        received,
                        total,
                    }) => {
                        if section == SECTION_SEARCH && start == 0 {
                            // How many, never what was typed.
                            log::info!("jellyfin: search: {} found", items.len());
                        }
                        l.next = Some(start + received);
                        // An empty page ends the list whatever the total says.
                        l.total = if received == 0 { start } else { total };
                        l.items.extend(items);
                        // The first results of a search: the focus goes to them.
                        let found = section == SECTION_SEARCH && start == 0 && !l.items.is_empty();
                        if found && j.nav.section == SECTION_SEARCH && j.nav.on_bar {
                            (j.nav.on_bar, j.nav.item) = (false, 0);
                        }
                    }
                    Err(e) => {
                        let why = explain(&e);
                        l.error = Some(why.clone());
                        // The list itself has no room to say so.
                        if !l.items.is_empty() {
                            j.app.notify(why, Tone::Info);
                        }
                    }
                }
            },
        );
    }

    /// After every action: load what focus is getting close to, again if it
    /// failed.
    fn reconcile(&mut self) {
        if self.place() == Place::Library {
            if let Some(l) = self.libraries.get_mut(self.nav.section) {
                l.error = None;
            }
            self.load_section();
        }
    }

    // ----------------------------------------------------------- setup ----

    fn connect(&mut self, typed: &str) {
        self.typed_server = typed.trim().to_string();
        let candidates = api::candidates(typed);
        if candidates.is_empty() {
            self.error = Some(
                "That isn't an address. It looks like 192.168.1.20:8096 or jellyfin.example.com."
                    .into(),
            );
            return;
        }
        self.busy = true;
        self.error = None;
        self.attempt += 1;
        if tvos_app::headless() {
            log::info!("jellyfin: headless, no server tried");
            return;
        }
        let (http, device, attempt) = (
            self.http.clone(),
            self.session.device_id.clone(),
            self.attempt,
        );
        std::thread::spawn(move || {
            let mut last = None;
            let mut found = None;
            for url in candidates {
                match Api::new(http.clone(), &url, &device, None).server() {
                    Ok(s) => {
                        found = Some(s);
                        break;
                    }
                    Err(e) => {
                        log::info!("jellyfin: {url}: {e}");
                        // A refused certificate says more than the silence
                        // of the addresses tried after it.
                        if last != Some(Error::Certificate) {
                            last = Some(e);
                        }
                    }
                }
            }
            later(move |j| {
                if j.attempt != attempt {
                    return;
                }
                j.busy = false;
                match (found, last) {
                    (Some(server), _) => j.connected(server),
                    (None, Some(e)) => j.error = Some(not_found(&j.typed_server, &e)),
                    (None, None) => {}
                }
            });
        });
    }

    fn connected(&mut self, server: Server) {
        log::info!("jellyfin: server {} at {}", server.name, server.url);
        self.use_server(server);
    }

    /// Use `server`, as it was left; the one in use stays signed in.
    fn use_server(&mut self, server: Server) {
        self.forget();
        self.typed_server.clear();
        self.typed_user.clear();
        self.session.use_server(server);
        self.show_server();
    }

    /// The server in use changed: its library, or who is watching.
    fn show_server(&mut self) {
        self.save();
        self.nav.reset();
        match self.session.user {
            Some(_) => self.load_section(),
            None if self.session.server.is_some() => self.load_users(),
            None => {}
        }
    }

    // --------------------------------------------------------- servers ----

    fn open_over(&mut self, o: Over) {
        self.error = None;
        self.scroll = 0.0;
        if matches!(o, Over::Add) {
            self.typed_server.clear();
        }
        self.over.push(o);
        self.nav.push();
    }

    /// Back where the list in front was opened from (`Nav` has the focus
    /// there already when it was Back).
    fn close_over(&mut self) {
        if let Some(Over::Add) = self.over.pop() {
            // Whatever was being tried is of no use any more.
            self.attempt += 1;
            self.busy = false;
        }
        self.error = None;
        self.scroll = 0.0;
    }

    /// Forget the server in use, signing out of it.
    fn remove_server(&mut self) {
        self.revoke();
        self.forget();
        self.typed_server.clear();
        self.session.remove_server();
        self.app.flash("Server removed", Tone::Info);
        self.show_server();
    }

    /// What a question asks, and what its button says.
    fn question(&self, q: Question) -> (String, String, &'static str) {
        let s = &self.session;
        let user = s.user.as_ref().map(|u| u.name.as_str()).unwrap_or_default();
        let server = s
            .server
            .as_ref()
            .map(|s| s.name.as_str())
            .unwrap_or_default();
        match q {
            Question::SignOut => (
                format!("Sign out {user}?"),
                format!("Watching from {server} again will take a password or a code. Your other servers stay signed in."),
                "Sign out",
            ),
            Question::Remove => (
                format!("Remove {server}?"),
                "It leaves this box's list, and you are signed out of it. Nothing changes on the server itself.".into(),
                "Remove",
            ),
        }
    }

    fn confirmed(&mut self, q: Question) {
        match q {
            Question::SignOut => self.sign_out(),
            Question::Remove => self.remove_server(),
        }
    }

    // -------------------------------------------------- sign in by code ----

    /// Ask for a code, show it and wait for it to be entered elsewhere.
    fn ask_code(&mut self) {
        self.busy = true;
        self.error = None;
        self.ask(
            |api| api.quick_connect().map(|q| (api, q)),
            |j, r| {
                j.busy = false;
                let (api, q) = match r {
                    Ok(x) => x,
                    Err(e) => return j.error = Some(explain(&e)),
                };
                let cancelled = Arc::new(AtomicBool::new(false));
                j.open_over(Over::Code(Code {
                    text: q.code.clone(),
                    cancelled: cancelled.clone(),
                }));
                log::info!("jellyfin: waiting for the code");
                let spawned = std::thread::Builder::new()
                    .name("code".into())
                    .spawn(move || {
                        let until = Instant::now() + CODE_LIFE;
                        let r = loop {
                            std::thread::sleep(CODE_POLL);
                            if cancelled.load(Ordering::Relaxed) {
                                return;
                            }
                            match api.quick_connect_approved(&q) {
                                Ok(true) => {
                                    break api.sign_in_with_code(&q).map_err(|e| explain(&e))
                                }
                                // Gone from the server.
                                Err(Error::Status(404)) => {
                                    break Err("The code expired. Ask for another one.".into())
                                }
                                _ if Instant::now() > until => {
                                    break Err("The code expired. Ask for another one.".into())
                                }
                                // Not yet, or the network is away for a moment.
                                _ => {}
                            }
                        };
                        later(move |j| {
                            // Cancelled meanwhile: the session made for it goes.
                            if cancelled.load(Ordering::Relaxed) {
                                return j.drop_session(api, r.ok());
                            }
                            j.close_code();
                            match r {
                                Ok(u) => j.signed_in(u),
                                Err(e) => j.error = Some(e),
                            }
                        });
                    });
                if let Err(e) = spawned {
                    log::error!("jellyfin: {e}");
                    j.close_code();
                }
            },
        );
    }

    fn close_code(&mut self) {
        if self.code().is_some() {
            self.close_over();
            self.nav.pop();
        }
    }

    /// Revoke a sign-in nobody waits for any more.
    fn drop_session(&self, api: Api, user: Option<User>) {
        let Some(user) = user else { return };
        let api = Api::new(
            self.http.clone(),
            &api.url,
            &self.session.device_id,
            Some(user),
        );
        std::thread::spawn(move || {
            let _ = api.sign_out();
        });
    }

    fn sign_in(&mut self, name: String, password: String) {
        self.busy = true;
        self.error = None;
        let user = name.clone();
        let Some(api) = self.api() else { return };
        if tvos_app::headless() {
            log::info!("jellyfin: headless, no request to {}", api.url);
            return;
        }
        let epoch = self.epoch;
        std::thread::spawn(move || {
            let r = api.sign_in(&name, &password);
            later(move |j| {
                // Nobody waits for it any more: the session made for it goes.
                if j.epoch != epoch {
                    return j.drop_session(api, r.ok());
                }
                j.busy = false;
                match r {
                    Ok(u) => j.signed_in(u),
                    // Typed again at once, unless the viewer has gone elsewhere.
                    Err(Error::Status(401)) if j.visible => j.type_text(
                        Typing::Password { user },
                        String::new(),
                        "Wrong user name or password. Try again, or press Back to change the name.",
                    ),
                    Err(Error::Status(401)) => {
                        j.error = Some("Wrong user name or password.".into())
                    }
                    Err(e) => j.error = Some(explain(&e)),
                }
            });
        });
    }

    fn signed_in(&mut self, user: User) {
        log::info!("jellyfin: signed in");
        self.forget();
        self.session.user = Some(user);
        self.save();
        self.nav.reset();
        self.load_section();
        self.refresh_next_up();
    }

    /// `missed`: the viewer didn't ask for it, keep it in the
    /// notifications.
    fn signed_out(&mut self, why: &str, missed: bool) {
        log::info!("jellyfin: signed out");
        self.forget();
        self.session.user = None;
        self.save();
        self.nav.reset();
        // Home's row was this account's.
        self.app.unpublish(next_up::CHANNEL);
        next_up::forget(&next_up::dir(self.app.data_dir()));
        if missed {
            self.app.notify(why, Tone::Info);
        } else {
            self.app.flash(why, Tone::Info);
        }
        self.load_users();
    }

    /// Sign out here and, quietly, on the server.
    fn sign_out(&mut self) {
        self.revoke();
        self.signed_out("Signed out of Jellyfin", false);
    }

    /// The server in use forgets our token.
    fn revoke(&self) {
        if self.session.user.is_none() {
            return;
        }
        if let Some(api) = self.api().filter(|_| !tvos_app::headless()) {
            std::thread::spawn(move || {
                if let Err(e) = api.sign_out() {
                    log::warn!("jellyfin: sign out: {e}");
                }
            });
        }
    }

    /// Ask for text with the system keyboard, `initial` in the field to
    /// correct; `why`, if not empty, says what went wrong with the last.
    fn type_text(&mut self, what: Typing, initial: String, why: &str) {
        let mut request = match &what {
            Typing::Server => TextRequest {
                title: "Server address".into(),
                subtitle: "of your Jellyfin server".into(),
                min_len: 1,
                max_len: MAX_TYPED,
                done_label: "Connect".into(),
                empty_hint: "Like 192.168.1.20:8096 or jellyfin.example.com".into(),
                layout: TextLayout::Address,
                ..Default::default()
            },
            Typing::User => TextRequest {
                title: "User name".into(),
                subtitle: "on your Jellyfin server".into(),
                min_len: 1,
                max_len: MAX_TYPED,
                done_label: "Next".into(),
                ..Default::default()
            },
            Typing::Password { user } => TextRequest {
                title: "Password".into(),
                subtitle: format!("for {user}"),
                secret: true,
                // A Jellyfin user may have no password.
                min_len: 0,
                max_len: MAX_TYPED,
                done_label: "Sign in".into(),
                empty_hint: "Leave empty if there is none".into(),
                ..Default::default()
            },
            Typing::Search => TextRequest {
                title: "Search".into(),
                subtitle: "in films and shows".into(),
                min_len: 1,
                max_len: MAX_TYPED,
                done_label: "Search".into(),
                ..Default::default()
            },
        };
        request.initial = initial;
        if !why.is_empty() {
            request.empty_hint = why.into();
        }
        let id = self.app.text_input(request);
        self.typing = Some((id, what));
    }

    /// The keyboard's text for the address, the user name or the password.
    fn typed(&mut self, what: Typing, text: String) {
        match what {
            Typing::Server => self.connect(&text),
            Typing::User => {
                self.typed_user = text.trim().to_string();
                let user = self.typed_user.clone();
                self.type_text(Typing::Password { user }, String::new(), "");
            }
            Typing::Password { user } => self.sign_in(user, text),
            // Spaces only: nothing to look for.
            Typing::Search if text.trim().is_empty() => {}
            Typing::Search => self.search(text.trim()),
        }
    }

    fn search(&mut self, query: &str) {
        self.query = query.to_string();
        self.searches += 1;
        self.libraries[SECTION_SEARCH] = Library::default();
        self.scroll = 0.0;
        self.nav.item = 0;
        self.load_section();
    }

    // ------------------------------------------------------------ rows ----

    /// The rows of the setup, what to do next first.
    fn setup_rows(&self) -> Vec<Row> {
        let row = |label: &str, description: &str, icon, open| Row {
            label: label.into(),
            description: description.into(),
            icon,
            open,
            ..Default::default()
        };
        match self.over.last() {
            Some(Over::Code(_)) => return vec![row("Cancel", "", "chevron-left", Open::Close)],
            Some(Over::Ask(q)) => {
                let (_, _, yes) = self.question(*q);
                let icon = if *q == Question::SignOut {
                    "accessibility"
                } else {
                    "info"
                };
                let yes = Row {
                    tone: 3,
                    ..row(yes, "", icon, Open::Yes(*q))
                };
                return vec![row("Cancel", "", "chevron-left", Open::Close), yes];
            }
            Some(Over::Servers) => {
                let about = |s: &Server, u: &Option<User>| match u {
                    Some(u) => format!("{} · {}", u.name, s.url),
                    None => format!("Not signed in · {}", s.url),
                };
                let mut rows = Vec::new();
                if let Some(s) = &self.session.server {
                    let mut r = row(&s.name, &about(s, &self.session.user), "check", Open::Close);
                    r.value = "In use".into();
                    rows.push(r);
                }
                for (i, a) in self.session.others.iter().enumerate() {
                    rows.push(row(
                        &a.server.name,
                        &about(&a.server, &a.user),
                        "ethernet",
                        Open::Switch(i),
                    ));
                }
                rows.push(row(
                    "Add a server",
                    "The others stay signed in",
                    "keyboard",
                    Open::Add,
                ));
                return rows;
            }
            Some(Over::Add) | None => {}
        }
        if self.addressing() {
            let mut rows = Vec::new();
            // The likeliest slip, one press away.
            if let Some(a) = self
                .error
                .as_ref()
                .and_then(|_| api::usual_port(&self.typed_server))
            {
                rows.push(row(
                    &format!("Try {a}"),
                    "Jellyfin usually answers on port 8096",
                    "restart",
                    Open::Connect(a),
                ));
            }
            rows.push(match self.typed_server.as_str() {
                "" => row(
                    "Enter the server's address",
                    "Like 192.168.1.20:8096 or jellyfin.example.com",
                    "keyboard",
                    Open::Address,
                ),
                a => row("Correct the address", a, "keyboard", Open::Address),
            });
            return rows;
        }
        let mut rows = Vec::new();
        if self.users_failed {
            rows.push(row("Try again", "", "restart", Open::Retry));
        }
        rows.extend(self.users.iter().map(|u| {
            row(
                &u.name,
                if u.has_password { "" } else { "No password" },
                "accessibility",
                Open::User(u.clone()),
            )
        }));
        if self.codes {
            rows.push(row(
                "Use your phone",
                "A code to enter in Jellyfin there; nothing to type here",
                "phone",
                Open::Code,
            ));
        }
        rows.push(row(
            "Type a user name and password",
            "",
            "keyboard",
            Open::Name,
        ));
        rows.push(row(
            "Servers",
            "Use another one, or add one",
            "ethernet",
            Open::Servers,
        ));
        rows.push(row("Remove this server", "", "info", Open::Remove));
        rows
    }

    /// Every row of the list in front.
    fn rows(&self) -> Vec<Row> {
        let row = |l: &str, v: &str, icon| Row {
            label: l.into(),
            value: v.into(),
            icon,
            ..Default::default()
        };
        match self.place() {
            Place::Setup | Place::Over => self.setup_rows(),
            Place::Library => {
                let user = self
                    .session
                    .user
                    .as_ref()
                    .map(|u| u.name.as_str())
                    .unwrap_or_default();
                let server = self
                    .session
                    .server
                    .as_ref()
                    .map(|s| s.name.as_str())
                    .unwrap_or_default();
                vec![
                    row("Servers", server, "ethernet"),
                    row("Sign out", user, "accessibility"),
                    row("Remove this server", "", "info"),
                ]
            }
            Place::Page => {
                let Some(p) = self.pages.last() else {
                    return vec![];
                };
                if p.playable() {
                    let at = p.item.resume_ms();
                    return if at > 0 {
                        vec![
                            row(&format!("Resume from {}", fmt_duration(at)), "", "play"),
                            row("Play from the beginning", "", "restart"),
                        ]
                    } else {
                        vec![row("Play", "", "play")]
                    };
                }
                if p.error.is_some() && p.children.is_empty() {
                    return vec![row("Try again", "", "restart")];
                }
                p.children
                    .iter()
                    .map(|c| {
                        let value = match (c.kind, c.played(), c.resume_ms()) {
                            (Kind::Season, true, _) | (_, true, 0) => "Watched".to_string(),
                            (Kind::Season, ..) => c
                                .unplayed()
                                .map(|n| format!("{n} to watch"))
                                .unwrap_or_default(),
                            (_, _, at) if at > 0 => format!("At {}", fmt_duration(at)),
                            _ => c.runtime_ms().map(minutes).unwrap_or_default(),
                        };
                        let label = match (c.kind, c.index_number) {
                            (Kind::Episode, Some(n)) => format!("{n}. {}", c.name),
                            _ => c.name.clone(),
                        };
                        row(
                            &label,
                            &value,
                            if c.kind == Kind::Season {
                                "folder"
                            } else {
                                "play"
                            },
                        )
                    })
                    .collect()
            }
        }
    }

    fn counts(&self) -> Counts {
        let place = self.place();
        let items = match (place, self.libraries.get(self.nav.section)) {
            (Place::Library, Some(l)) => l.items.len(),
            _ => self.rows().len(),
        };
        Counts { place, items }
    }

    // --------------------------------------------------------- effects ----

    fn effect(&mut self, e: Effect) {
        match e {
            Effect::Section(_) => {
                self.scroll = 0.0;
                // Coming back to a section that failed tries again.
                if let Some(l) = self.libraries.get_mut(self.nav.section) {
                    l.error = None;
                }
                self.load_section();
            }
            Effect::Search => self.type_text(Typing::Search, self.query.clone(), ""),
            Effect::Parent if !self.over.is_empty() => self.close_over(),
            Effect::Parent => {
                self.pages.pop();
                self.scroll = 0.0;
            }
            Effect::Open(i) => match self.place() {
                Place::Setup | Place::Over => self.setup_open(i),
                Place::Library if self.nav.section == SECTION_ACCOUNT => match i {
                    0 => self.open_over(Over::Servers),
                    1 => self.open_over(Over::Ask(Question::SignOut)),
                    _ => self.open_over(Over::Ask(Question::Remove)),
                },
                Place::Library => {
                    let item = self
                        .libraries
                        .get(self.nav.section)
                        .and_then(|l| l.items.get(i))
                        .cloned();
                    if let Some(item) = item {
                        self.open(item, String::new());
                    }
                }
                Place::Page => self.page_open(i),
            },
        }
    }

    fn setup_open(&mut self, i: usize) {
        if self.busy {
            return;
        }
        match self
            .setup_rows()
            .get(i)
            .map(|r| r.open.clone())
            .unwrap_or_default()
        {
            Open::Nothing => {}
            Open::Retry => self.load_users(),
            Open::Address => self.type_text(Typing::Server, self.typed_server.clone(), ""),
            Open::Connect(a) => self.connect(&a),
            Open::User(u) if u.has_password => {
                self.type_text(Typing::Password { user: u.name }, String::new(), "")
            }
            Open::User(u) => self.sign_in(u.name, String::new()),
            Open::Code => self.ask_code(),
            Open::Name => self.type_text(Typing::User, self.typed_user.clone(), ""),
            Open::Servers => self.open_over(Over::Servers),
            Open::Add => self.open_over(Over::Add),
            Open::Remove => self.open_over(Over::Ask(Question::Remove)),
            Open::Switch(i) => {
                if let Some(a) = self.session.others.get(i) {
                    let server = a.server.clone();
                    log::info!("jellyfin: server {} at {}", server.name, server.url);
                    self.use_server(server);
                }
            }
            Open::Yes(q) => {
                self.close_over();
                self.nav.pop();
                self.confirmed(q);
            }
            Open::Close => {
                self.close_over();
                self.nav.pop();
            }
        }
    }

    /// The page of `item`, its seasons or episodes loading.
    fn open(&mut self, item: Item, series: String) {
        let loading = matches!(item.kind, Kind::Series | Kind::Season);
        self.pages.push(Page {
            item,
            series,
            children: vec![],
            loading,
            error: None,
        });
        self.nav.push();
        self.scroll = 0.0;
        if loading {
            self.load_children();
        }
    }

    /// The seasons or episodes of the page in front.
    fn load_children(&mut self) {
        let Some(p) = self.pages.last_mut() else {
            return;
        };
        p.loading = true;
        p.error = None;
        let (id, kind, series) = (p.item.id.clone(), p.item.kind, p.series.clone());
        let of = id.clone();
        self.ask(
            move |api| {
                if kind == Kind::Series {
                    api.seasons(&id)
                } else {
                    api.episodes(&series, &id)
                }
            },
            move |j, r| {
                // Not necessarily the page in front any more.
                let Some(p) = j.pages.iter_mut().find(|p| p.item.id == of) else {
                    return;
                };
                p.loading = false;
                match r {
                    Ok(l) => p.children = l.items,
                    Err(e) => p.error = Some(explain(&e)),
                }
            },
        );
    }

    fn page_open(&mut self, i: usize) {
        let Some(p) = self.pages.last() else { return };
        if p.playable() {
            let (item, at) = (p.item.clone(), p.item.resume_ms());
            return self.play(item, if i == 0 { at } else { 0 });
        }
        if p.error.is_some() && p.children.is_empty() {
            return self.load_children();
        }
        let series = if p.item.kind == Kind::Series {
            p.item.id.clone()
        } else {
            p.series.clone()
        };
        let Some(c) = p.children.get(i).cloned() else {
            return;
        };
        match c.kind {
            Kind::Episode if c.resume_ms() == 0 => self.play(c, 0),
            Kind::Season | Kind::Episode | Kind::Movie => self.open(c, series),
            _ => self.app.flash("TV OS can't open this", Tone::Info),
        }
    }

    // -------------------------------------------------------- playback ----

    /// Play `item` from `at_ms`: its details and poster first, for the
    /// player's About and Chapters; without them it plays all the same.
    fn play(&mut self, item: Item, at_ms: u64) {
        if self.api().is_none() || self.starting {
            return;
        }
        if tvos_app::headless() {
            return self.start_playing(item, at_ms, None);
        }
        self.starting = true;
        let dir = playing::dir(self.app.data_dir());
        let it = item.clone();
        self.ask(
            move |api| playing::fetch(&api, &it, &dir),
            move |j, r| {
                j.starting = false;
                let r = r
                    .map_err(|e| log::info!("jellyfin: playing without About and chapters: {e}"))
                    .ok();
                j.start_playing(item, at_ms, r);
            },
        );
    }

    fn start_playing(
        &mut self,
        item: Item,
        at_ms: u64,
        details: Option<(api::Details, Option<PathBuf>)>,
    ) {
        let Some(api) = self.api() else { return };
        let title = if item.kind == Kind::Episode && !item.series_name.is_empty() {
            item.series_name.clone()
        } else {
            item.name.clone()
        };
        let server = self
            .session
            .server
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let subtitle = if item.kind == Kind::Episode {
            full_name(&item)
        } else {
            server
        };
        let url = api.stream_url(&item.id);
        let (about, chapters) = match &details {
            Some((d, poster)) => (
                Some(playing::about(&item, d, poster.as_deref())),
                playing::chapters(d),
            ),
            None => (None, vec![]),
        };
        // The token goes in the headers: the URL is logged and shown.
        self.app.play(PlayRequest {
            url: url.clone(),
            title,
            subtitle,
            start_ms: at_ms,
            headers: api.headers(),
            about,
            chapters,
        });
        self.playing = Some(Playing {
            api,
            id: item.id,
            url,
            session: session::device_id(),
            started: false,
            resume_ms: (at_ms > 0).then_some(at_ms),
        });
    }

    fn tell(&mut self, what: Report, position: u64, paused: bool) {
        let Some(p) = self.playing.as_mut().filter(|p| p.started) else {
            return;
        };
        let position_ms = match p.resume_ms {
            Some(at) if position + 15_000 < at => at,
            _ => {
                p.resume_ms = None;
                position
            }
        };
        let told = Told {
            api: p.api.clone(),
            what,
            id: p.id.clone(),
            session: p.session.clone(),
            position_ms,
            paused,
        };
        if self.tell.is_none() {
            self.tell = teller();
        }
        if let Some((tx, _)) = &self.tell {
            let _ = tx.send(told);
        }
    }

    /// The shell's news of the title playing: opened (the first), then
    /// played, paused, and every few seconds in between.
    fn progress(&mut self, p: PlaybackProgress) {
        let Some(playing) = self.playing.as_mut().filter(|x| x.url == p.url) else {
            return;
        };
        let what = if playing.started {
            Report::Progress
        } else {
            Report::Started
        };
        playing.started = true;
        self.tell(what, p.position_ms, p.paused);
    }

    /// Playback is over, however it ended.
    fn ended(&mut self, r: PlaybackResult) {
        if self.playing.as_ref().is_some_and(|p| p.url == r.url) {
            self.tell(Report::Stopped, r.position_ms, true);
            self.playing = None;
            // Next up changes with what was watched, once the server has
            // heard where it stopped.
            slint::Timer::single_shot(NEXT_UP_AFTER_PLAYBACK, || with(|j| j.refresh_next_up()));
        }
    }

    /// Play item `id` from where it was left (a card on Home).
    fn play_id(&mut self, id: String) {
        if self.session.user.is_none() {
            return self.app.flash("Sign in to Jellyfin to play it", Tone::Info);
        }
        self.ask(
            move |api| api.item(&id),
            |j, r| match r {
                Ok(item) => {
                    let at = item.resume_ms();
                    j.play(item, at);
                }
                Err(e) => j.app.flash(explain(&e), Tone::Warning),
            },
        );
    }

    /// Fetch Next up and put it on Home (an empty list takes the row off).
    fn refresh_next_up(&mut self) {
        if self.session.user.is_none() {
            return;
        }
        let dir = next_up::dir(self.app.data_dir());
        self.ask(
            move |api| next_up::fetch(&api, &dir),
            |j, r| match r {
                Ok(items) if items.is_empty() => j.app.unpublish(next_up::CHANNEL),
                Ok(items) => j.app.publish(next_up::channel(&items)),
                // Home keeps the row it had.
                Err(e) => log::warn!("jellyfin: Next up: {}", explain(&e)),
            },
        );
    }

    /// The app is stopped: give the server a moment to hear where playback
    /// stopped (Home stops playback, then the app).
    fn stopping(&mut self) {
        let Some((tx, thread)) = self.tell.take() else {
            return;
        };
        drop(tx);
        let until = Instant::now() + STOP_WAIT;
        while !thread.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The server's word on an item after it was watched.
    fn item_changed(&mut self, item: Item) {
        // The show and season it is of have one more or less to watch.
        let above: Vec<String> = match item.kind {
            Kind::Episode => self
                .pages
                .iter()
                .map(|p| &p.item)
                .filter(|i| matches!(i.kind, Kind::Series | Kind::Season))
                .map(|i| i.id.clone())
                .collect(),
            _ => vec![],
        };
        for id in above {
            self.ask(
                move |api| api.item(&id),
                |j, r| {
                    if let Ok(i) = r {
                        j.item_changed(i)
                    }
                },
            );
        }
        let put = |i: &mut Item| {
            if i.id == item.id {
                *i = item.clone();
            }
        };
        self.libraries
            .iter_mut()
            .flat_map(|l| l.items.iter_mut())
            .for_each(put);
        for p in &mut self.pages {
            put(&mut p.item);
            p.children.iter_mut().for_each(put);
        }
    }

    // ------------------------------------------------------------ view ----

    /// The poster of `item` if it is here; asked for if not.
    fn poster(&mut self, item: &Item) -> Option<slint::Image> {
        if !item.has_poster() {
            return None;
        }
        if let Some(p) = self.posters.get(&item.id) {
            let p = p.clone();
            if let Some(i) = self.poster_order.iter().position(|x| *x == item.id) {
                if let Some(id) = self.poster_order.remove(i) {
                    self.poster_order.push_back(id);
                }
            }
            return p;
        }
        if tvos_app::headless() {
            return None;
        }
        let api = self.api()?;
        let queue = self.queue.get_or_insert_with(|| {
            let q: PosterQueue = Default::default();
            for _ in 0..POSTER_WORKERS {
                let q = q.clone();
                let _ = std::thread::Builder::new()
                    .name("posters".into())
                    .spawn(move || poster_worker(q));
            }
            q
        });
        let mut forgotten = Vec::new();
        {
            let mut g = queue.0.lock().unwrap();
            if g.len() >= POSTERS_QUEUED {
                forgotten.push(g.remove(0).id);
            }
            g.push(PosterJob {
                epoch: self.epoch,
                api,
                id: item.id.clone(),
            });
            queue.1.notify_one();
        }
        self.posters.insert(item.id.clone(), None);
        self.poster_order.push_back(item.id.clone());
        if self.poster_order.len() > POSTERS_KEPT {
            forgotten.extend(self.poster_order.pop_front());
        }
        for id in forgotten {
            self.posters.remove(&id);
            self.poster_order.retain(|x| *x != id);
        }
        None
    }

    /// Scroll so that row `row` of `n`, `pitch` high, shows with a little
    /// of its neighbours.
    fn scroll_to(&mut self, row: usize, n: usize, pitch: f32, top: f32) -> f32 {
        let viewport = 1080.0 - top;
        let content = n as f32 * pitch + 48.0;
        let at = row as f32 * pitch;
        let margin = if pitch > 200.0 { 40.0 } else { pitch };
        let mut s = self.scroll;
        s = s
            .max(at + pitch + margin - viewport)
            .min(at - margin.min(at));
        self.scroll = s.clamp(0.0, (content - viewport).max(0.0));
        self.scroll
    }

    /// Push the state to the window.
    fn sync(&mut self) {
        let c = self.counts();
        self.nav.clamp(&c);
        let Some(ui) = self.ui.upgrade() else { return };
        let place = self.place();
        let section = self.nav.section;
        let grid = place == Place::Library && section != SECTION_ACCOUNT;
        let top = if self.code().is_some() {
            CODE_LIST_TOP
        } else if grid && section == SECTION_SEARCH {
            SEARCH_LIST_TOP
        } else {
            LIST_TOP[place as usize]
        };
        ui.set_place(place as i32);
        ui.set_section(section as i32);
        ui.set_in_content(self.nav.in_content);
        ui.set_on_bar(self.nav.on_bar);
        ui.set_query(self.query.as_str().into());

        let (mut title, mut info, mut overview, mut empty) =
            (String::new(), String::new(), String::new(), String::new());
        match place {
            Place::Over if self.code().is_some() => {
                title = "Enter this code on your phone".into();
                info = "Open Jellyfin there, signed in. In your profile, choose Quick Connect and enter the code. This screen then goes on by itself.".into();
            }
            Place::Over if matches!(self.over.last(), Some(Over::Servers)) => {
                title = "Your servers".into();
                info = "Choose the one to watch from. Each stays signed in.".into();
            }
            Place::Over if matches!(self.over.last(), Some(Over::Ask(_))) => {
                let Some(Over::Ask(q)) = self.over.last() else {
                    unreachable!()
                };
                (title, info, _) = self.question(*q);
            }
            Place::Setup | Place::Over => {
                match self.session.server.as_ref().filter(|_| !self.addressing()) {
                    None => {
                        title = "Connect to your server".into();
                        info = "Enter the address you open in a browser to use Jellyfin.".into();
                    }
                    Some(s) => {
                        title = "Who's watching?".into();
                        let plain = if s.url.starts_with("http://") {
                            " · Not encrypted"
                        } else {
                            ""
                        };
                        info = format!("{} · {}{plain}", s.name, s.url);
                    }
                }
                empty = match (&self.error, self.busy) {
                    (Some(e), _) => e.clone(),
                    (None, true) if self.addressing() => {
                        format!("Connecting to {}…", self.typed_server)
                    }
                    (None, true) => "Connecting…".into(),
                    _ => String::new(),
                };
            }
            Place::Library => {
                title = SECTIONS[section].into();
                if let Some(l) = self.libraries.get(section) {
                    if l.items.is_empty() {
                        empty = match (&l.error, l.next) {
                            (Some(e), _) => e.clone(),
                            _ if section == SECTION_SEARCH && self.query.is_empty() => {
                                "Find a film or a show by its name.".into()
                            }
                            (None, None) if section == SECTION_SEARCH => "Searching…".into(),
                            (None, None) => "Loading…".into(),
                            _ if section == SECTION_SEARCH => {
                                format!("No film or show matches “{}”.", self.query)
                            }
                            _ if section == SECTION_FILMS => "This server has no films.".into(),
                            _ => "This server has no shows.".into(),
                        };
                    }
                }
            }
            Place::Page => {
                if let Some(p) = self.pages.last() {
                    title = full_name(&p.item);
                    info = details(&p.item);
                    overview = p.item.overview.clone();
                    if !p.playable() && p.children.is_empty() {
                        empty = match (&p.error, p.loading) {
                            (Some(e), _) => e.clone(),
                            (None, true) => "Loading…".into(),
                            _ => "Nothing to watch here.".into(),
                        };
                    }
                }
            }
        }
        ui.set_heading(title.into());
        ui.set_info(info.into());
        ui.set_overview(overview.into());
        ui.set_empty_text(empty.into());
        ui.set_error(matches!(place, Place::Setup | Place::Over) && self.error.is_some());
        ui.set_step(match self.over.last() {
            Some(Over::Servers | Over::Ask(_)) => 0,
            _ if self.addressing() => 1,
            _ => 2,
        });
        ui.set_code(
            self.code()
                .map(|c| c.text.as_str())
                .unwrap_or_default()
                .into(),
        );

        if place == Place::Page {
            // A season without a poster shows its show's.
            let item = self
                .pages
                .iter()
                .rev()
                .map(|p| p.item.clone())
                .find(|i| i.has_poster());
            let poster = item.and_then(|i| self.poster(&i));
            ui.set_has_poster(poster.is_some());
            ui.set_poster(poster.unwrap_or_default());
        }

        if grid {
            let n = self.libraries[section].items.len();
            let item = self.nav.item;
            let scroll = self.scroll_to(item / COLUMNS, n.div_ceil(COLUMNS), POSTER_ROW, top);
            let first = ((scroll / POSTER_ROW) as usize).saturating_sub(1) * COLUMNS;
            let shown: Vec<Item> = self.libraries[section]
                .items
                .iter()
                .skip(first)
                .take(5 * COLUMNS)
                .cloned()
                .collect();
            // Asked for last, loaded first: the top of the screen.
            let mut tiles: Vec<PosterTile> = shown
                .iter()
                .rev()
                .map(|i| {
                    let poster = self.poster(i);
                    let subtitle = match (i.kind, i.unplayed()) {
                        // Films and shows together: which one it is.
                        (k, _) if section == SECTION_SEARCH => {
                            let what = if k == Kind::Series { "Show" } else { "Film" };
                            i.production_year
                                .map(|y| format!("{what} · {y}"))
                                .unwrap_or_else(|| what.into())
                        }
                        (Kind::Series, Some(n)) if n > 0 => plural(n, "episode"),
                        _ => i.production_year.map(|y| y.to_string()).unwrap_or_default(),
                    };
                    PosterTile {
                        title: i.name.as_str().into(),
                        subtitle: subtitle.into(),
                        has_poster: poster.is_some(),
                        poster: poster.unwrap_or_default(),
                        progress: i.progress(),
                        watched: i.played(),
                    }
                })
                .collect();
            tiles.reverse();
            update_model(&self.m_tiles, tiles);
            ui.set_focus_index(item as i32);
            ui.set_first(first as i32);
            ui.set_scroll(scroll);
            return;
        }
        let rows = self.rows();
        let focus = if place == Place::Library {
            self.nav.item
        } else {
            self.nav.row
        };
        let pitch = if matches!(place, Place::Setup | Place::Over) {
            SETUP_ROW
        } else {
            ROW
        };
        let scroll = self.scroll_to(focus, rows.len(), pitch, top);
        let first = ((scroll / pitch) as usize).saturating_sub(1);
        let count = ((1080.0 - top) / pitch).ceil() as usize + 3;
        let icons = ui.global::<Icons>();
        let icon = |name: &str| match name {
            "keyboard" => icons.get_keyboard(),
            "accessibility" => icons.get_accessibility(),
            "ethernet" => icons.get_ethernet(),
            "play" => icons.get_play(),
            "restart" => icons.get_restart(),
            "folder" => icons.get_folder(),
            "phone" => icons.get_phone(),
            "chevron-left" => icons.get_chevron_left(),
            "check" => icons.get_check(),
            "info" => icons.get_info(),
            _ => Default::default(),
        };
        let rows: Vec<SettingRow> = rows
            .into_iter()
            .skip(first)
            .take(count)
            .map(|r| SettingRow {
                label: r.label.into(),
                value: r.value.into(),
                description: r.description.into(),
                icon: icon(r.icon),
                tone: r.tone,
                kind: 2,
                ..Default::default()
            })
            .collect();
        update_model(&self.m_rows, rows);
        ui.set_focus_index(focus as i32);
        ui.set_first(first as i32);
        ui.set_scroll(scroll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_names() {
        assert_eq!(minutes(5_520_000), "1 h 32 min");
        assert_eq!(minutes(20_000), "1 min");
        assert_eq!(plural(1, "episode"), "1 episode");
        assert_eq!(fmt_duration(3_723_000), "1:02:03");
        let mut e = Item::default();
        e.name = "Pilot".into();
        e.kind = Kind::Episode;
        (e.parent_index_number, e.index_number) = (Some(1), Some(2));
        assert_eq!(full_name(&e), "S1 · E2 · Pilot");
        e.kind = Kind::Movie;
        assert_eq!(full_name(&e), "Pilot");
    }

    #[test]
    fn posters_fill_their_frame_and_damaged_ones_are_refused() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(300, 100, image::Rgb([9, 8, 7]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let p = decode_poster(png.get_ref()).unwrap();
        assert_eq!((p.width(), p.height()), POSTER);
        let mut thin = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 8000)
            .write_to(&mut thin, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_poster(thin.get_ref()).unwrap().height(), POSTER.1);
        assert!(decode_poster(b"not a picture").is_err());
    }

    #[test]
    fn a_server_not_found_says_what_to_check() {
        let e = Error::Network("Connect error".into());
        assert!(!not_found("nas:1", &e).contains("http://"));
        assert!(not_found("a.example", &e).contains("http://"));
    }

    #[test]
    fn a_refused_certificate_never_suggests_plain_http() {
        for m in [
            not_found("a.example", &Error::Certificate),
            not_found("nas:1", &Error::Certificate),
            explain(&Error::Certificate),
        ] {
            assert!(m.contains("date") && !m.contains("http://"), "{m}");
        }
    }

    #[test]
    fn errors_name_no_address() {
        assert!(explain(&Error::Status(500)).contains("500"));
        assert!(explain(&Error::Status(401)).contains("Sign in"));
    }
}
