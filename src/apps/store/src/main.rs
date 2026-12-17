//! App Store: lists the apps of repositories, and asks the system to
//! install, update and remove them. A system app (decisions 0022, 0028).
//!
//! A repository is a `matte-repo.toml` that lists apps (repo.rs); the
//! system's are in policy/store.toml, the viewer's in the store's data
//! folder (`repositories.json`). Each app's latest release is what its OCI
//! repository's `latest` tag points to, its signature checked by the
//! system. The system installs it (`org.matte.apps.v1`, decision 0060):
//! the store hands over each repository's keys, asks for the release by
//! digest and follows the job, which goes on if the store is closed. An
//! installed app remembers its repository (`installed.json`), so its
//! updates never come from another.
//!
//! Repository files and pictures are kept on disk with their ETag
//! (fetch.rs): the store opens with what it had, then refreshes. What is
//! installed comes from the shell (the system API's `Apps` news); once an
//! app is in place, the shell reads the apps' folders again and Home shows
//! it. Everything that waits on the network runs on a thread.

mod fetch;
mod repo;
mod search;

slint::include_modules!();

use fetch::Cache;
use repo::{Index, Source, StoreApp};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use matte_app::{
    Action, App, AppInfo, AppSource, Event, SystemEvent, SystemRequest, TextLayout, TextRequest,
    Tone,
};
use matte_api::apps;
use matte_policy::{AppsPolicy, StorePolicy};

/// This system's version, for an app's `min_os`.
const OS_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether this system is older than an app's `min_os`. A development
/// build (`0.0.0-dev`, CI sets the real version) is never too old.
fn too_old(min_os: &str) -> bool {
    OS_VERSION != "0.0.0-dev" && repo::older(OS_VERSION, min_os)
}

/// Grid columns (as screen.slint).
const COLS: usize = 4;

/// Pictures are made at the size they're drawn at, in logical pixels (as
/// screen.slint), times the window's scale (`matte_picture`): an app's tile
/// in the grid, focused (a quarter of the row less the gaps, 16:9, grown
/// 6%; it shows less of it unfocused), on its page, and a screenshot.
const GRID_TILE: (f32, f32) = (
    (1920.0 - 2.0 * 96.0 - 3.0 * 40.0) / 4.0 * 1.06,
    (1920.0 - 2.0 * 96.0 - 3.0 * 40.0) / 4.0 * 9.0 / 16.0 * 1.06,
);
const PAGE_TILE: (f32, f32) = (560.0, 315.0);
const SHOT: (f32, f32) = (400.0, 225.0);

/// A picture made for one size: its URL (or an installed app's folder),
/// and the size in physical pixels.
type PictureKey = (String, (u32, u32));

/// A repository the store reads.
#[derive(Debug, Clone)]
struct Repository {
    /// As typed or as policy/store.toml has it: what identifies it.
    location: String,
    url: Result<String, String>,
    /// From policy/store.toml: the viewer can't remove it.
    builtin: bool,
    /// The last copy read (kept on disk, or fresh).
    index: Option<Index>,
    /// Why the last refresh failed.
    error: Option<String>,
    loading: bool,
}

impl Repository {
    fn new(location: &str, builtin: bool) -> Self {
        Repository {
            location: location.into(),
            url: repo::locate(location),
            builtin,
            index: None,
            error: None,
            loading: false,
        }
    }

    fn name(&self) -> String {
        self.index
            .as_ref()
            .map(|i| i.name.clone())
            .unwrap_or_else(|| self.location.clone())
    }
}

/// A card of the grid.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// An app, by its repository's location.
    App(String, StoreApp),
    /// Installed from a repository that no longer lists it.
    Unlisted(String),
}

/// The grid's header, above the cards: what has the focus there.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Head {
    Search,
    /// The gear: the store's settings (its repositories and sign-ins).
    Settings,
}

#[derive(Debug, Clone, PartialEq)]
enum Screen {
    Grid,
    /// An app's page: its repository's location, its id.
    App(String, String),
    Unlisted(String),
    /// The store's own settings: its repositories, the sign-ins.
    Settings,
}

/// What the system keyboard is asked for.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Repository,
    /// What to look for in every repository.
    Search,
    /// Signing in to a registry or GitHub: its host, then the user name,
    /// then the password or token.
    Host,
    User(String),
    Secret(String, String),
}

/// How long a picture kept is shown without asking its server whether
/// it changed.
const PICTURES_FRESH: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// An app's latest release, being looked up or as it was.
#[derive(Debug, Clone, PartialEq)]
enum Lookup {
    Looking,
    Found(Found),
    Failed(String),
}

/// How long a latest release looked up is taken as it is without asking
/// again: a page opens on it at once, and it is checked again behind it
/// once older.
const RELEASES_FRESH: std::time::Duration = std::time::Duration::from_secs(3600);

/// A release that can be installed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Found {
    version: String,
    /// What is downloaded, in bytes.
    size: u64,
    /// The signed OCI artifact, by digest: what the system installs.
    reference: String,
    /// A sandboxed app's permissions (its manifest's).
    permissions: Vec<String>,
}

/// A latest release kept in `releases.json`, so that the store opens
/// with the releases it already looked up.
#[derive(serde::Serialize, serde::Deserialize)]
struct KeptRelease {
    location: String,
    id: String,
    /// When it was looked up, in seconds since the epoch.
    checked: u64,
    found: Found,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The latest release of `oci`, from the system: what its `latest` tag
/// points to, signature checked with its repository's keys, payload not
/// downloaded. It must be app `id`'s, for this box.
fn oci_latest(oci: &str, id: &str) -> Result<Found, String> {
    let reference = format!("{oci}:{}", repo::OCI_TAG);
    let r: apps::InspectReply =
        apps::call(apps::INSPECT, &apps::Reference { reference }).map_err(|e| apps::reason(&e))?;
    let m = matte_app_manifest::parse(r.manifest.as_bytes()).map_err(|e| e.to_string())?;
    if m.id != id {
        return Err(format!("it is {}, not {id}", m.id));
    }
    Ok(Found {
        version: m.version.clone(),
        size: r.payload_size.max(0) as u64,
        reference: format!("{oci}@{}", r.digest),
        permissions: m
            .permissions
            .iter()
            .filter(|p| !p.implicit())
            .map(|p| p.name().to_string())
            .collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Do {
    Install,
    Update,
    /// Open the installed app (the shell starts it over the App Store).
    Open,
    /// The bin button: a dialog that asks before uninstalling.
    Uninstall,
    Remove,
}

/// An install, update or removal under way.
#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: String,
    what: Do,
    done: u64,
    total: u64,
    /// The system's job (an install or update), once it said its number.
    number: Option<i64>,
    /// Converting: the download is done, the end not known.
    converting: bool,
    /// Install pressed before its latest release was known: it is being
    /// looked up, and asked for once found.
    waiting: bool,
    /// The repository it comes from (for `installed.json`) and its name.
    location: Option<String>,
    name: String,
}

struct Store {
    app: App,
    ui: slint::Weak<StoreWindow>,
    cache: Cache,
    repos: Vec<Repository>,
    /// System apps' ids: a repository can't list them.
    system: HashSet<String>,
    /// Every app the shell knows (`None` until it said).
    installed: Option<Vec<AppInfo>>,
    /// The repository each installed app came from, by id.
    origin: HashMap<String, String>,
    /// Latest releases, by (repository, id).
    releases: HashMap<(String, String), Lookup>,
    /// When each release found was looked up (seconds since the epoch).
    checked: HashMap<(String, String), u64>,
    /// The lookups under way. A release found before stays shown meanwhile.
    looking: HashSet<(String, String)>,
    /// The releases still to look up ahead of the viewer (issue #85), one
    /// at a time, and the one under way.
    prefetch: VecDeque<(String, StoreApp)>,
    prefetching: Option<(String, String)>,
    /// Pictures by URL: `None` while fetched or if it failed.
    pictures: HashMap<PictureKey, Option<slint::Image>>,
    /// The window's scale the pictures were made for: another, and they
    /// are made again.
    pictures_scale: f32,
    /// Installed apps' tiles, by folder.
    tiles: RefCell<HashMap<PictureKey, Option<CardData>>>,
    screen: Screen,
    focus: usize,
    /// The search bar or the gear, above the grid, has the focus.
    head: Option<Head>,
    /// What the grid is narrowed to (empty: every app).
    query: String,
    button: usize,
    row: usize,
    /// Remove was pressed once: OK again does it.
    confirm: bool,
    /// The system keyboard's request, while it is open, and what for.
    asking: Option<u32>,
    ask_for: Ask,
    /// Sign-ins appd keeps (issue #103): host and user name, never the
    /// secret. Read when Repositories opens.
    accounts: Vec<(String, String)>,
    /// "Uninstall <app>?" is open, with Cancel (0) or Uninstall (1) focused.
    dialog: Option<usize>,
    job: Option<Job>,
    m_cards: Rc<VecModel<CardData>>,
    m_facts: Rc<VecModel<SharedString>>,
    m_buttons: Rc<VecModel<ButtonData>>,
    m_shots: Rc<VecModel<slint::Image>>,
    m_perms: Rc<VecModel<PermissionRow>>,
    m_repos: Rc<VecModel<RepoRow>>,
}

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Store)) {
    STORE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            f(s);
            s.clamp();
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
fn later(f: impl FnOnce(&mut Store) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .expect("spawn");
}

use matte_app::update_model;

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            log::warn!("store: {}: {e}", path.display());
            T::default()
        }),
        Err(_) => T::default(),
    }
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) {
    let tmp = path.with_extension("new");
    let r = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))
        .and_then(|()| std::fs::write(&tmp, serde_json::to_vec_pretty(value).unwrap_or_default()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = r {
        log::warn!("store: can't save {}: {e}", path.display());
    }
}

/// The ids of the system's apps (the first apps folder).
fn system_ids(policy: Option<&AppsPolicy>) -> HashSet<String> {
    let Some(dir) = policy.and_then(|p| p.app_dirs().into_iter().next()) else {
        return HashSet::new();
    };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| matte_app::manifest::load(&e.path()).ok())
        .map(|m| m.id)
        .collect()
}

fn main() {
    let app = match matte_app::start() {
        Ok(a) => a,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(2);
        }
    };
    let ui = StoreWindow::new().expect("window");
    ui.set_reduce_motion(app.preferences().reduce_motion);
    let m_cards = Rc::new(VecModel::default());
    let m_facts = Rc::new(VecModel::default());
    let m_buttons = Rc::new(VecModel::default());
    let m_shots = Rc::new(VecModel::default());
    let m_perms = Rc::new(VecModel::default());
    let m_repos = Rc::new(VecModel::default());
    ui.set_cards(ModelRc::from(m_cards.clone()));
    ui.set_facts(ModelRc::from(m_facts.clone()));
    ui.set_buttons(ModelRc::from(m_buttons.clone()));
    ui.set_shots(ModelRc::from(m_shots.clone()));
    ui.set_permissions(ModelRc::from(m_perms.clone()));
    ui.set_repos(ModelRc::from(m_repos.clone()));

    let data = app.data_dir().to_path_buf();
    let builtin = StorePolicy::load()
        .map(|p| p.repositories)
        .unwrap_or_else(|e| {
            log::error!("{e}");
            Vec::new()
        });
    let mut repos: Vec<Repository> = builtin.iter().map(|l| Repository::new(l, true)).collect();
    for l in read_json::<Vec<String>>(&data.join("repositories.json")) {
        if !repos.iter().any(|r| r.location == l) {
            repos.push(Repository::new(&l, false));
        }
    }
    let apps_policy = AppsPolicy::load().ok();
    let mut store = Store {
        app: app.clone(),
        ui: ui.as_weak(),
        cache: Cache::new(&data.join("cache")),
        repos,
        system: system_ids(apps_policy.as_ref()),
        installed: None,
        origin: read_json(&data.join("installed.json")),
        releases: HashMap::new(),
        checked: HashMap::new(),
        looking: HashSet::new(),
        prefetch: VecDeque::new(),
        prefetching: None,
        pictures: HashMap::new(),
        pictures_scale: 1.0,
        tiles: RefCell::new(HashMap::new()),
        screen: Screen::Grid,
        focus: 0,
        head: None,
        query: String::new(),
        button: 0,
        row: 0,
        confirm: false,
        asking: None,
        ask_for: Ask::Repository,
        accounts: Vec::new(),
        dialog: None,
        job: None,
        m_cards,
        m_facts,
        m_buttons,
        m_shots,
        m_perms,
        m_repos,
    };
    // What was kept first: the store opens with it, even offline.
    for i in 0..store.repos.len() {
        store.read_kept(i);
    }
    for k in read_json::<Vec<KeptRelease>>(&data.join("releases.json")) {
        let key = (k.location, k.id);
        store.checked.insert(key.clone(), k.checked);
        store.releases.insert(key, Lookup::Found(k.found));
    }
    STORE.with(|s| *s.borrow_mut() = Some(store));
    app.on_event(|e| with(|s| s.event(e)));
    if matte_app::headless() {
        app.on_script_step(|step| {
            let mut known = true;
            with(|s| known = s.script_step(step));
            known
        });
        with(|s| s.installed = Some(Vec::new()));
    } else {
        app.system(SystemRequest::Subscribe);
        with(|s| {
            for i in 0..s.repos.len() {
                s.refresh(i);
            }
        });
        follow_jobs();
    }
    ui.show().expect("show");
    if let Err(e) = app.run() {
        log::error!("{e}");
    }
}

/// An installed app, as the shell would describe it (headless runs).
fn info(id: &str, version: &str) -> AppInfo {
    AppInfo {
        id: id.into(),
        name: id.into(),
        version: version.into(),
        source: AppSource::Sandboxed,
        dir: format!("{}/{id}", matte_api::appd::APPS_DIR),
        icon: None,
        handles: vec![],
        default_for: vec![],
        running: false,
        channels: 0,
        live_tv: false,
        live_channels: 0,
        error: None,
    }
}

/// A sandboxed app's permission, as the viewer reads it.
/// A permission as its page lists it: what it allows, said plainly.
fn permission(p: &str, icons: &Icons) -> PermissionRow {
    let (title, detail, icon) = match p {
        "network" => (
            "Uses the internet",
            "Reaches servers on the internet and on your network",
            icons.get_wifi(),
        ),
        "storage.shared.media:ro" => (
            "Reads your drives",
            "Sees the files of the USB drives and disks plugged in",
            icons.get_drive(),
        ),
        "storage.shared.media:rw" => (
            "Reads and changes your drives",
            "Adds, changes and deletes files on the drives plugged in",
            icons.get_drive(),
        ),
        "apps.install" => (
            "Installs and uninstalls apps",
            "Asks the system for apps, and removes the ones it installed",
            icons.get_download(),
        ),
        "input.gamepad" => (
            "Reads your game controllers",
            "Gets every button and stick, and makes them rumble, while it is on screen",
            icons.get_play(),
        ),
        "input.keyboard" => (
            "Reads your keyboard as it is",
            "Gets every key you press when it asks, while it is on screen. Ctrl+Alt+Esc still goes Home",
            icons.get_keyboard(),
        ),
        "input.mouse" => (
            "Reads your mouse and touchpad",
            "Gets their motion and clicks when it asks, while it is on screen",
            icons.get_mouse(),
        ),
        p => (p, "", icons.get_lock()),
    };
    PermissionRow {
        title: title.into(),
        detail: detail.into(),
        icon,
    }
}

/// Hand a repository's file, as just fetched, to the system: the signing
/// keys of its sandboxed apps are in it (decision 0036). The system keeps
/// them as this store's, so apps installed from a repository later removed
/// here still launch.
fn hand_keys(location: &str, text: &str) {
    let r = apps::call::<_, matte_api::Empty>(
        apps::SET_REPOSITORY_KEYS,
        &apps::SetRepositoryKeys {
            repository: location.into(),
            text: text.into(),
        },
    );
    if let Err(e) = r {
        log::warn!(
            "store: {location}: the system didn't take its keys: {}",
            apps::reason(&e)
        );
    }
}

/// The system's jobs for this store, on a thread for as long as the store
/// runs: what is under way shows on its page, also after the store was
/// closed and opened again.
fn follow_jobs() {
    spawn("jobs", || loop {
        let watch = apps::connect().ok().and_then(|mut c| {
            matte_api::rpc::send_call(&mut c, apps::JOBS, &matte_api::Empty {}, true, &[]).ok()?;
            Some(c)
        });
        if let Some(mut c) = watch {
            let mut first = true;
            while let Ok(r) = matte_api::rpc::recv_reply::<apps::JobsReply>(&mut c) {
                let jobs = r.parameters.jobs;
                later(move |s| {
                    for j in jobs {
                        s.job_news(j, first);
                    }
                });
                first = false;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    });
}

/// "5.2 MB".
fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

fn rgb(hex: &str) -> slint::Color {
    let c = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or(0)
    };
    slint::Color::from_rgb_u8(c(1), c(3), c(5))
}

impl Store {
    fn data(&self) -> PathBuf {
        self.app.data_dir().to_path_buf()
    }

    fn save_repos(&self) {
        let mine: Vec<&String> = self
            .repos
            .iter()
            .filter(|r| !r.builtin)
            .map(|r| &r.location)
            .collect();
        write_json(&self.data().join("repositories.json"), &mine);
    }

    /// The releases found, for the next time the store opens.
    fn save_releases(&self) {
        let kept: Vec<KeptRelease> = self
            .releases
            .iter()
            .filter_map(|(k, l)| match l {
                Lookup::Found(f) => Some(KeptRelease {
                    location: k.0.clone(),
                    id: k.1.clone(),
                    checked: self.checked.get(k).copied().unwrap_or(0),
                    found: f.clone(),
                }),
                _ => None,
            })
            .collect();
        write_json(&self.data().join("releases.json"), &kept);
    }

    fn save_origin(&self) {
        write_json(&self.data().join("installed.json"), &self.origin);
    }

    /// Read repository `i`'s copy kept on disk.
    fn read_kept(&mut self, i: usize) {
        let Ok(url) = self.repos[i].url.clone() else {
            return;
        };
        if let Some(bytes) = self.cache.kept(&url) {
            if let Ok(index) = repo::parse(&url, &String::from_utf8_lossy(&bytes), &self.system) {
                self.repos[i].index = Some(index);
            }
        }
    }

    /// Fetch repository `i` again, then its apps' tiles and the releases
    /// of the apps installed from it.
    fn refresh(&mut self, i: usize) {
        let r = &mut self.repos[i];
        let url = match &r.url {
            Ok(u) => u.clone(),
            Err(e) => {
                r.error = Some(e.clone());
                return;
            }
        };
        r.loading = true;
        let location = r.location.clone();
        let (cache, system) = (self.cache.clone(), self.system.clone());
        log::info!("store: refreshing {location}");
        spawn("refresh", move || {
            let r = cache.fetch(&url, 2 << 20).and_then(|b| {
                let text = String::from_utf8_lossy(&b);
                let index = repo::parse(&url, &text, &system)?;
                if index
                    .apps
                    .iter()
                    .any(|a| matches!(a.source, Source::Oci(_)))
                {
                    hand_keys(&location, &text);
                }
                Ok(index)
            });
            if let Err(e) = &r {
                log::warn!("store: {location}: {e}");
            }
            later(move |s| {
                let Some(repo) = s.repos.iter_mut().find(|x| x.location == location) else {
                    return;
                };
                repo.loading = false;
                match r {
                    Ok(index) => {
                        for skipped in &index.skipped {
                            log::warn!("store: {location}: skipped {skipped}");
                        }
                        repo.index = Some(index);
                        repo.error = None;
                    }
                    Err(e) => repo.error = Some(e),
                }
                s.after_refresh(&location);
            });
        });
    }

    /// A repository was read: its tiles, and its installed apps' updates.
    fn after_refresh(&mut self, location: &str) {
        let Some(index) = self
            .repos
            .iter()
            .find(|r| r.location == location)
            .and_then(|r| r.index.clone())
        else {
            return;
        };
        for a in &index.apps {
            if let Some(icon) = &a.icon {
                self.want_picture(icon, GRID_TILE);
            }
            if self.fresh(location, &a.id) || matches!(a.source, Source::Unavailable(_)) {
                continue;
            }
            if self.installed(&a.id).is_some() && self.from(&a.id, location) {
                self.look_up(location, a);
            } else if self.installed.is_some() {
                // Looked up before the viewer opens it: its page is ready.
                self.prefetch.push_back((location.to_string(), a.clone()));
            }
        }
        self.prefetch_next();
    }

    /// A lookup ended: the install waiting for it goes on, or says why it
    /// can't.
    fn release_known(&mut self, key: &(String, String)) {
        let Some(job) = self
            .job
            .clone()
            .filter(|j| j.waiting && j.id == key.1 && j.location.as_ref() == Some(&key.0))
        else {
            return;
        };
        match self.releases.get(key).cloned() {
            Some(Lookup::Found(r)) => {
                self.ask_system(job.what, job.id, job.location, job.name, Some(r));
            }
            Some(Lookup::Failed(e)) => self.done(&key.1, Err(e)),
            _ => {}
        }
    }

    /// The next release to look up ahead of the viewer, once the last one
    /// is done: one at a time, so the system isn't asked for every app at
    /// once.
    fn prefetch_next(&mut self) {
        if self.prefetching.is_some() {
            return;
        }
        while let Some((loc, a)) = self.prefetch.pop_front() {
            let key = (loc.clone(), a.id.clone());
            if self.fresh(&loc, &a.id) || self.looking.contains(&key) {
                continue;
            }
            self.prefetching = Some(key);
            self.look_up(&loc, &a);
            return;
        }
    }

    /// The card focused on the grid: its release first, as it is the one
    /// likely opened next.
    fn prefetch_focused(&mut self) {
        if let Some(Item::App(loc, a)) = self.items().get(self.focus).cloned() {
            if !self.fresh(&loc, &a.id) {
                self.look_up(&loc, &a);
            }
        }
    }

    /// Whether `id`'s latest release from `location` was found less than
    /// `RELEASES_FRESH` ago.
    fn fresh(&self, location: &str, id: &str) -> bool {
        let key = (location.to_string(), id.to_string());
        self.found(location, id).is_some()
            && self
                .checked
                .get(&key)
                .is_some_and(|t| now().saturating_sub(*t) < RELEASES_FRESH.as_secs())
    }

    /// The window's scale: pictures are made at their size times it, so
    /// that the renderer copies them pixel for pixel.
    fn scale(&self) -> f32 {
        self.ui
            .upgrade()
            .map_or(1.0, |ui| ui.window().scale_factor())
    }

    /// The scale changed (the shell's display mode): every picture is made
    /// again, from the files kept on disk.
    fn rescale_pictures(&mut self) {
        self.pictures_scale = self.scale();
        self.pictures.clear();
        self.tiles.borrow_mut().clear();
        let mut want: Vec<(String, (f32, f32))> = self
            .repos
            .iter()
            .filter_map(|r| r.index.as_ref())
            .flat_map(|i| i.apps.iter())
            .filter_map(|a| a.icon.clone())
            .map(|icon| (icon, GRID_TILE))
            .collect();
        if let Screen::App(loc, id) = &self.screen {
            if let Some(a) = self.store_app(loc, id) {
                want.extend(a.icon.iter().map(|i| (i.clone(), PAGE_TILE)));
                want.extend(a.screenshots.iter().take(2).map(|s| (s.clone(), SHOT)));
            }
        }
        for (url, size) in want {
            self.want_picture(&url, size);
        }
    }

    /// Fetch a picture for `size` (logical pixels), once.
    fn want_picture(&mut self, url: &str, size: (f32, f32)) {
        let px = matte_picture::px(size, self.scale());
        let key = (url.to_string(), px);
        if self.pictures.contains_key(&key) || matte_app::headless() {
            return;
        }
        self.pictures.insert(key.clone(), None);
        let cache = self.cache.clone();
        spawn("picture", move || {
            // The copy kept shows at once (issue #85); the server is asked
            // whether it changed at most once a day.
            let kept = cache.kept(&key.0);
            if let Some(buf) = kept.as_ref().and_then(|b| fetch::picture(b, px).ok()) {
                let k = key.clone();
                later(move |s| {
                    s.pictures.insert(k, Some(matte_picture::rgba_image(buf)));
                });
                if cache.fresh(&key.0, PICTURES_FRESH) {
                    return;
                }
            }
            let r = cache
                .fetch(&key.0, 8 << 20)
                .and_then(|b| {
                    if kept.as_ref() == Some(&b) {
                        Err(String::new()) // unchanged: already shown
                    } else {
                        Ok(b)
                    }
                })
                .and_then(|b| fetch::picture(&b, px));
            if matches!(&r, Err(e) if e.is_empty()) {
                return;
            }
            if let Err(e) = &r {
                log::warn!("store: picture {}: {e}", key.0);
            }
            if let Ok(buf) = r {
                later(move |s| {
                    s.pictures.insert(key, Some(matte_picture::rgba_image(buf)));
                });
            }
        });
    }

    /// The picture at `url` made for `size` (logical pixels), once there.
    fn picture(&self, url: Option<&str>, size: (f32, f32)) -> Option<slint::Image> {
        let key = (url?.to_string(), matte_picture::px(size, self.scale()));
        self.pictures.get(&key).cloned().flatten()
    }

    /// Look for app `a`'s latest release.
    fn look_up(&mut self, location: &str, a: &StoreApp) {
        if matches!(a.source, Source::Unavailable(_)) {
            return; // nothing to look up: it can't be installed
        }
        let key = (location.to_string(), a.id.clone());
        if !self.looking.insert(key.clone()) {
            return;
        }
        // A release found before stays shown while it is checked again.
        if !matches!(self.releases.get(&key), Some(Lookup::Found(_))) {
            self.releases.insert(key.clone(), Lookup::Looking);
        }
        log::info!("store: looking up {} from {}", a.id, a.source.place());
        if matte_app::headless() {
            return; // never the network without a shell
        }
        let a = a.clone();
        spawn("lookup", move || {
            let r = match &a.source {
                Source::Oci(oci) => oci_latest(oci, &a.id),
                Source::Unavailable(why) => Err(why.clone()),
            };
            match &r {
                Ok(r) => log::info!("store: {}: latest release {}", a.id, r.version),
                Err(e) => log::warn!("store: {}: {e}", a.id),
            }
            later(move |s| {
                s.looking.remove(&key);
                match r {
                    Ok(found) => {
                        s.checked.insert(key.clone(), now());
                        s.releases.insert(key.clone(), Lookup::Found(found));
                        s.save_releases();
                    }
                    // Offline, say: the release found before still holds.
                    Err(_) if matches!(s.releases.get(&key), Some(Lookup::Found(_))) => {}
                    Err(e) => {
                        s.releases.insert(key.clone(), Lookup::Failed(e));
                    }
                }
                s.release_known(&key);
                if s.prefetching.as_ref() == Some(&key) {
                    s.prefetching = None;
                    s.prefetch_next();
                }
            });
        });
    }

    /// An app as the system has it, if it does.
    fn installed(&self, id: &str) -> Option<&AppInfo> {
        self.installed
            .as_ref()?
            .iter()
            .find(|a| a.id == id && a.error.is_none())
    }

    /// The installed app `id` is the one of repository `location`: it came
    /// from there, or it doesn't say (copied by hand, or installed before
    /// the store kept it) and that repository adopts it.
    fn from(&self, id: &str, location: &str) -> bool {
        self.origin.get(id).is_none_or(|o| o == location)
    }

    fn repo(&self, location: &str) -> Option<&Repository> {
        self.repos.iter().find(|r| r.location == location)
    }

    fn store_app(&self, location: &str, id: &str) -> Option<StoreApp> {
        self.repo(location)?
            .index
            .as_ref()?
            .apps
            .iter()
            .find(|a| a.id == id)
            .cloned()
    }

    /// The cards, in order. Searching: the apps of every repository that
    /// match, the best first, and nothing else.
    fn items(&self) -> Vec<Item> {
        let terms = search::terms(&self.query);
        if !terms.is_empty() {
            let mut found: Vec<(u8, Item)> = self
                .repos
                .iter()
                .flat_map(|r| {
                    let name = r.name();
                    let terms = &terms;
                    r.index.iter().flat_map(|i| &i.apps).filter_map(move |a| {
                        search::rank(a, &name, terms)
                            .map(|n| (n, Item::App(r.location.clone(), a.clone())))
                    })
                })
                .collect();
            // Stable: repositories and their apps keep their order.
            found.sort_by_key(|(n, _)| *n);
            return found.into_iter().map(|(_, i)| i).collect();
        }
        let mut items = Vec::new();
        for r in &self.repos {
            for a in r.index.iter().flat_map(|i| &i.apps) {
                items.push(Item::App(r.location.clone(), a.clone()));
            }
        }
        // Installed from a repository that doesn't list it (any more).
        let mut unlisted: Vec<&String> = self
            .origin
            .iter()
            .filter(|(id, loc)| {
                self.installed(id).is_some()
                    && self.store_app(loc, id).is_none()
                    && self.repo(loc).is_none_or(|r| r.index.is_some())
            })
            .map(|(id, _)| id)
            .collect();
        unlisted.sort();
        items.extend(unlisted.into_iter().cloned().map(Item::Unlisted));
        items
    }

    fn release(&self, location: &str, id: &str) -> Option<&Lookup> {
        self.releases.get(&(location.to_string(), id.to_string()))
    }

    fn found(&self, location: &str, id: &str) -> Option<&Found> {
        match self.release(location, id) {
            Some(Lookup::Found(r)) => Some(r),
            _ => None,
        }
    }

    /// What a page's buttons do, in order.
    fn actions(&self) -> Vec<Do> {
        if self.installed.is_none() || self.job.is_some() {
            return vec![];
        }
        // The system installs sandboxed apps only: an app put in place by
        // hand (or by a store before decision 0060) can only be opened.
        let can = |id: &str, loc: Option<&str>| match self.installed(id) {
            Some(i) => i.source != AppSource::Installed,
            None => loc.and_then(|l| self.store_app(l, id)).is_some(),
        };
        let ok = match &self.screen {
            Screen::App(loc, id) => can(id, Some(loc)),
            Screen::Unlisted(id) => can(id, None),
            _ => true,
        };
        if !ok {
            return vec![];
        }
        match &self.screen {
            Screen::App(loc, id) => {
                let Some(a) = self.store_app(loc, id) else {
                    return vec![];
                };
                let release = self.found(loc, id);
                match self.installed(id) {
                    Some(i) if i.source == AppSource::System => vec![Do::Open],
                    Some(_) if !self.from(id, loc) => vec![Do::Open],
                    Some(i) if release.is_some_and(|r| repo::older(&i.version, &r.version)) => {
                        vec![Do::Open, Do::Update, Do::Uninstall]
                    }
                    Some(_) => vec![Do::Open, Do::Uninstall],
                    None if a
                        .min_os
                        .as_deref()
                        .is_some_and(too_old) =>
                    {
                        vec![]
                    }
                    // Its page says why instead.
                    None if matches!(a.source, Source::Unavailable(_)) => vec![],
                    // Its release not known yet: Install looks it up first.
                    None => vec![Do::Install],
                }
            }
            Screen::Unlisted(id) if self.installed(id).is_some() => vec![Do::Open, Do::Uninstall],
            _ => vec![],
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Action { action, .. } => self.on_action(action),
            Event::System(SystemEvent::Apps { apps }) => {
                let first = self.installed.is_none();
                self.installed = Some(apps);
                self.tiles.borrow_mut().clear();
                if first {
                    // Now it is known what is installed: look for updates.
                    for loc in self
                        .repos
                        .iter()
                        .map(|r| r.location.clone())
                        .collect::<Vec<_>>()
                    {
                        self.after_refresh(&loc);
                    }
                }
            }
            Event::TextEntered { id, text } if Some(id) == self.asking => {
                self.asking = None;
                let what = std::mem::replace(&mut self.ask_for, Ask::Repository);
                match (what, text) {
                    (Ask::Search, Some(t)) => self.search(&t),
                    (Ask::Search, None) => {}
                    (what, Some(t)) => self.signing_in(what, t),
                    (_, None) => {}
                }
            }
            Event::Preferences(p) => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_reduce_motion(p.reduce_motion);
                }
            }
            _ => {}
        }
    }

    /// Steps of its own for headless runs (screenshots and tests, without a
    /// shell or the network): `index:<file>` (the first repository's file),
    /// `installed:<id>@<version>`, `release:<id>@<version>` (its latest
    /// release, from the first repository), `oci-release:<id>@<version>`
    /// (the same, a signed OCI artifact), `busy:<id>@<percent>`,
    /// `typed:<text>` (a repository typed in), `search:<text>` (typed in
    /// the search bar, `+` for a space).
    fn script_step(&mut self, step: &str) -> bool {
        let (kind, arg) = step.split_once(':').unwrap_or((step, ""));
        let at = |arg: &str| -> (String, String) {
            let (a, b) = arg.split_once('@').unwrap_or((arg, "1"));
            (a.into(), b.into())
        };
        match kind {
            "index" => {
                let Ok(text) = std::fs::read_to_string(arg) else {
                    return false;
                };
                let Some(r) = self.repos.first_mut() else {
                    return false;
                };
                let url = r.url.clone().unwrap_or_default();
                match repo::parse(&url, &text, &self.system) {
                    Ok(i) => r.index = Some(i),
                    Err(e) => r.error = Some(e),
                }
            }
            "installed" => {
                let (id, version) = at(arg);
                let mut apps = self.installed.clone().unwrap_or_default();
                apps.push(info(&id, &version));
                self.installed = Some(apps);
            }
            "release" | "oci-release" => {
                let (id, version) = at(arg);
                let Some(loc) = self.repos.first().map(|r| r.location.clone()) else {
                    return false;
                };
                let found = Found {
                    version,
                    size: 1_840_000,
                    reference: format!("ghcr.io/o/{id}@sha256:{}", "0".repeat(64)),
                    permissions: vec!["network".into()],
                };
                let key = (loc, id);
                self.releases.insert(key.clone(), Lookup::Found(found));
                self.release_known(&key);
            }
            "busy" => {
                let (id, pct) = at(arg);
                self.job = Some(Job {
                    id: id.clone(),
                    what: Do::Install,
                    done: pct.parse().unwrap_or(0),
                    total: 100,
                    number: None,
                    converting: false,
                    waiting: false,
                    location: None,
                    name: id,
                });
            }
            "typed" => self.add_repo(arg),
            "search" => self.search(&arg.replace('+', " ")),
            // The repositories being read for the first time.
            "loading" => {
                for r in &mut self.repos {
                    r.loading = true;
                }
            }
            _ => return false,
        }
        true
    }

    fn on_action(&mut self, action: Action) {
        if !matches!(action, Action::Ok) {
            self.confirm = false;
        }
        match self.screen.clone() {
            Screen::Grid if self.head.is_some() => match action {
                Action::Ok if self.head == Some(Head::Search) => self.ask_search(),
                Action::Ok => self.open_settings(),
                Action::Right => self.head = Some(Head::Settings),
                Action::Left => self.head = Some(Head::Search),
                Action::Down if !self.items().is_empty() => self.head = None,
                Action::Back if !self.query.is_empty() => self.search(""),
                Action::Back => self.app.close(),
                _ => {}
            },
            Screen::Grid => {
                let n = self.items().len();
                let f = self.focus;
                match action {
                    Action::Up if f < COLS => self.head = Some(Head::Search),
                    Action::Back if !self.query.is_empty() => self.search(""),
                    Action::Left if f % COLS > 0 => self.focus -= 1,
                    Action::Right if f % COLS < COLS - 1 && f + 1 < n => self.focus += 1,
                    Action::Up if f >= COLS => self.focus -= COLS,
                    Action::Down if (f / COLS + 1) * COLS < n => self.focus = (f + COLS).min(n - 1),
                    Action::Ok => self.open(),
                    Action::Back => self.app.close(),
                    _ => {}
                }
                if self.focus != f {
                    self.prefetch_focused();
                }
            }
            Screen::Settings => {
                // The repositories, the sign-ins, then Add a repository and
                // Sign in.
                let (r, a) = (self.repos.len(), self.accounts.len());
                let n = r + a + 2;
                match action {
                    Action::Up if self.row > 0 => self.row -= 1,
                    Action::Down if self.row + 1 < n => self.row += 1,
                    Action::Ok if self.row == r + a => self.ask(),
                    Action::Ok if self.row == r + a + 1 => self.ask_sign_in(Ask::Host),
                    Action::Ok if self.row >= r => self.sign_out(self.row - r),
                    Action::Ok => self.remove_repo(self.row),
                    Action::Back => {
                        // Back on the gear it was opened with.
                        self.screen = Screen::Grid;
                        self.head = Some(Head::Settings);
                    }
                    _ => {}
                }
            }
            Screen::App(..) | Screen::Unlisted(_) => {
                let n = self.actions().len();
                if let Some(f) = self.dialog {
                    // "Uninstall <app>?": Cancel or Uninstall; Back is Cancel.
                    match action {
                        Action::Left | Action::Right => self.dialog = Some(1 - f),
                        Action::Ok => {
                            self.dialog = None;
                            if f == 1 {
                                self.press(Do::Remove);
                            }
                        }
                        Action::Back => self.dialog = None,
                        _ => {}
                    }
                    return;
                }
                match action {
                    Action::Left if self.button > 0 => self.button -= 1,
                    Action::Right if self.button + 1 < n => self.button += 1,
                    Action::Ok => {
                        if let Some(what) = self.actions().get(self.button).copied() {
                            self.press(what);
                        }
                    }
                    Action::Back => self.screen = Screen::Grid,
                    _ => {}
                }
            }
        }
    }

    /// OK on a card.
    fn open(&mut self) {
        let Some(item) = self.items().get(self.focus).cloned() else {
            return;
        };
        self.button = 0;
        match item {
            Item::App(loc, a) => {
                // Its latest release: the one kept shows at once, looked up
                // again behind it once old; again if the last lookup failed.
                if !self.fresh(&loc, &a.id) {
                    self.look_up(&loc, &a);
                }
                if let Some(icon) = &a.icon {
                    self.want_picture(icon, PAGE_TILE);
                }
                for shot in a.screenshots.iter().take(2) {
                    self.want_picture(shot, SHOT);
                }
                self.screen = Screen::App(loc, a.id);
            }
            Item::Unlisted(id) => self.screen = Screen::Unlisted(id),
        }
    }

    /// The gear: the store's settings, on its first row.
    fn open_settings(&mut self) {
        self.row = 0;
        self.screen = Screen::Settings;
        self.read_accounts();
    }

    /// The sign-ins appd keeps, read again (on a thread: appd may be slow).
    fn read_accounts(&mut self) {
        if matte_app::headless() {
            return;
        }
        spawn("accounts", || {
            use matte_api::appd;
            let r = appd::call::<_, appd::CredentialsReply>(appd::CREDENTIALS, &matte_api::Empty {});
            later(move |s| match r {
                Ok(r) => {
                    s.accounts = r.hosts.into_iter().map(|c| (c.host, c.username)).collect();
                }
                Err(e) => log::warn!("store: sign-ins: {}", appd::reason(&e)),
            });
        });
    }

    /// The system keyboard, for the next part of a sign-in.
    fn ask_sign_in(&mut self, what: Ask) {
        let (title, subtitle, secret, min_len, layout, done) = match &what {
            Ask::Host => (
                "Sign in".to_string(),
                "Where: github.com for private GitHub repositories and their packages, or a registry such as registry.example.org".to_string(),
                false,
                3,
                TextLayout::Address,
                "Next",
            ),
            Ask::User(host) => (
                "User name".into(),
                format!("For {host}. Empty with a GitHub token."),
                false,
                0,
                TextLayout::Address,
                "Next",
            ),
            Ask::Secret(host, _) => (
                "Password or token".into(),
                format!("For {host}. A GitHub token needs read access to the repository and its packages."),
                true,
                1,
                TextLayout::Text,
                "Sign in",
            ),
            Ask::Repository => return self.ask(),
            Ask::Search => return self.ask_search(),
        };
        self.ask_for = what;
        self.asking = Some(self.app.text_input(TextRequest {
            title,
            subtitle,
            secret,
            min_len,
            max_len: 4096,
            done_label: done.into(),
            layout,
            ..Default::default()
        }));
    }

    /// The keyboard gave the next part of a sign-in (None: it was left).
    fn signing_in(&mut self, what: Ask, text: String) {
        match what {
            Ask::Host => self.ask_sign_in(Ask::User(text.trim().to_string())),
            Ask::User(host) => self.ask_sign_in(Ask::Secret(host, text.trim().to_string())),
            Ask::Secret(host, user) => {
                let name = host.clone();
                spawn("sign in", move || {
                    use matte_api::appd;
                    let r = appd::call::<_, matte_api::Empty>(
                        appd::SET_CREDENTIAL,
                        &appd::SetCredential {
                            host,
                            username: user,
                            secret: text,
                        },
                    );
                    later(move |s| {
                        match r {
                            Ok(_) => s.app.flash(format!("Signed in to {name}"), Tone::Success),
                            Err(e) => {
                                let e = appd::reason(&e);
                                log::warn!("store: signing in to {name}: {e}");
                                let plain = format!("Couldn't sign in to {name}. Try again later.");
                                s.app
                                    .flash(matte_settings::reason_or(e, plain), Tone::Warning)
                            }
                        }
                        s.read_accounts();
                        // Repositories that couldn't be read may be private.
                        for i in 0..s.repos.len() {
                            if s.repos[i].error.is_some() {
                                s.refresh(i);
                            }
                        }
                    });
                });
            }
            Ask::Repository => self.add_repo(&text),
            Ask::Search => self.search(&text),
        }
    }

    /// OK on a sign-in: OK again forgets it.
    fn sign_out(&mut self, i: usize) {
        let Some((host, _)) = self.accounts.get(i).cloned() else {
            return;
        };
        if !self.confirm {
            self.confirm = true;
            return;
        }
        self.confirm = false;
        spawn("sign out", move || {
            use matte_api::appd;
            let r = appd::call::<_, matte_api::Empty>(
                appd::REMOVE_CREDENTIAL,
                &appd::Host { host: host.clone() },
            );
            later(move |s| {
                match r {
                    Ok(_) => s.app.flash(format!("Signed out of {host}"), Tone::Success),
                    Err(e) => {
                        let e = appd::reason(&e);
                        log::warn!("store: signing out of {host}: {e}");
                        let plain = format!("Couldn't sign out of {host}. Try again later.");
                        s.app
                            .flash(matte_settings::reason_or(e, plain), Tone::Warning)
                    }
                }
                s.read_accounts();
            });
        });
    }

    /// Open the system keyboard for a repository.
    /// The system keyboard for the search bar, what is searched in it.
    fn ask_search(&mut self) {
        self.ask_for = Ask::Search;
        self.asking = Some(self.app.text_input(TextRequest {
            title: "Search".into(),
            subtitle: "The apps of every repository".into(),
            initial: self.query.clone(),
            max_len: 100,
            done_label: "Search".into(),
            empty_hint: "Empty: every app again".into(),
            ..Default::default()
        }));
    }

    /// Narrow the grid to the apps matching `query` (all of them when it
    /// is blank). The first found has the focus; none, the bar keeps it.
    fn search(&mut self, query: &str) {
        self.query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        log::info!("store: search {:?}", self.query);
        self.focus = 0;
        self.head = self.items().is_empty().then_some(Head::Search);
        self.prefetch_focused();
    }

    fn ask(&mut self) {
        self.ask_for = Ask::Repository;
        self.asking = Some(self.app.text_input(TextRequest {
            title: "Add a repository".into(),
            subtitle:
                "owner/repository on GitHub, owner/repository@branch, or an https link".into(),
            min_len: 3,
            max_len: 300,
            done_label: "Add".into(),
            layout: TextLayout::Address,
            ..Default::default()
        }));
    }

    fn add_repo(&mut self, text: &str) {
        let location = text.trim().to_string();
        let url = match repo::locate(&location) {
            Ok(u) => u,
            Err(e) => {
                log::info!("store: {location:?}: {e}");
                self.app.flash(e, Tone::Warning);
                return;
            }
        };
        if self.repos.iter().any(|r| r.url.as_ref() == Ok(&url)) {
            self.app
                .flash(format!("{location} is already there"), Tone::Info);
            return;
        }
        log::info!("store: adding repository {location}");
        self.repos.push(Repository::new(&location, false));
        self.save_repos();
        self.screen = Screen::Settings;
        self.row = self.repos.len() - 1;
        let i = self.repos.len() - 1;
        if !matte_app::headless() {
            self.refresh(i);
        }
    }

    fn remove_repo(&mut self, i: usize) {
        let Some(r) = self.repos.get(i) else { return };
        if r.builtin {
            self.app.flash("This one comes with Matte", Tone::Info);
            return;
        }
        if !self.confirm {
            self.confirm = true;
            return;
        }
        self.confirm = false;
        let r = self.repos.remove(i);
        log::info!("store: removing repository {}", r.location);
        self.save_repos();
        self.app.flash(
            format!("{} was removed: its installed apps stay", r.name()),
            Tone::Success,
        );
    }

    fn clamp(&mut self) {
        self.focus = self.focus.min(self.items().len().saturating_sub(1));
        self.button = self.button.min(self.actions().len().saturating_sub(1));
        self.row = self.row.min(self.repos.len() + self.accounts.len() + 1);
    }

    /// A page's button.
    fn press(&mut self, what: Do) {
        let (id, location, release) = match &self.screen {
            Screen::App(loc, id) => {
                let release = self.found(loc, id).cloned();
                (id.clone(), Some(loc.clone()), release)
            }
            Screen::Unlisted(id) => (id.clone(), None, None),
            _ => return,
        };
        let Some(name) = self.installed(&id).map(|i| i.name.clone()).or_else(|| {
            location
                .as_ref()
                .and_then(|l| self.store_app(l, &id))
                .map(|a| a.name)
        }) else {
            return;
        };
        match what {
            Do::Open => {
                log::info!("store: Open {id}");
                self.app.system(SystemRequest::OpenApp { id });
                return;
            }
            Do::Uninstall => {
                self.dialog = Some(0);
                return;
            }
            _ => {}
        }
        let reference = match (what, release, &location) {
            (Do::Remove, _, _) => None,
            (_, Some(r), _) => Some(r),
            (_, None, Some(loc)) => {
                // Looked up first, then asked for (`release_known`).
                let Some(a) = self.store_app(loc, &id) else {
                    return;
                };
                log::info!("store: {what:?} {id} once its latest release is known");
                self.job = Some(Job {
                    id: id.clone(),
                    what,
                    done: 0,
                    total: 0,
                    number: None,
                    converting: false,
                    waiting: true,
                    location: location.clone(),
                    name,
                });
                self.look_up(loc, &a);
                return;
            }
            (_, None, None) => return,
        };
        self.ask_system(what, id, location, name, reference);
    }

    /// Have the system install `reference` (or uninstall `id` without
    /// one), and follow it as this store's job.
    fn ask_system(
        &mut self,
        what: Do,
        id: String,
        location: Option<String>,
        name: String,
        reference: Option<Found>,
    ) {
        self.job = Some(Job {
            id: id.clone(),
            what,
            done: 0,
            total: reference.as_ref().map_or(0, |r| r.size),
            number: None,
            converting: false,
            waiting: false,
            location: location.clone(),
            name: name.clone(),
        });
        log::info!("store: {what:?} {id}");
        if matte_app::headless() {
            return; // never a download without a shell
        }
        spawn("install", move || match reference {
            // Asked for: the system runs it, Jobs says how it goes.
            Some(r) => {
                let reply = apps::call::<_, apps::InstallReply>(
                    apps::INSTALL,
                    &apps::Reference {
                        reference: r.reference,
                    },
                );
                later(move |s| match reply {
                    Ok(n) => {
                        if let Some(j) = s.job.as_mut().filter(|j| j.id == id) {
                            j.number = Some(n.job);
                        }
                    }
                    Err(e) => s.done(&id, Err(apps::reason(&e))),
                });
            }
            None => {
                let r = apps::call::<_, matte_api::Empty>(
                    apps::UNINSTALL,
                    &apps::Id { id: id.clone() },
                )
                .map(|_| ())
                .map_err(|e| apps::reason(&e));
                later(move |s| s.done(&id, r));
            }
        });
    }

    /// News of one of the system's jobs for this store. Those under way
    /// when the store opens show on their app's page; how one ended, the
    /// system said already (Home's notification).
    fn job_news(&mut self, j: apps::Job, first: bool) {
        let Some(id) = j.id.clone() else {
            return; // its manifest isn't fetched yet
        };
        if first && !j.state.ended() && self.job.is_none() {
            let location = self.origin.get(&id).cloned().or_else(|| {
                self.repos
                    .iter()
                    .find(|r| self.store_app(&r.location, &id).is_some())
                    .map(|r| r.location.clone())
            });
            let update = self.installed(&id).is_some();
            self.job = Some(Job {
                id: id.clone(),
                what: if update { Do::Update } else { Do::Install },
                done: 0,
                total: 0,
                number: Some(j.job),
                converting: false,
                waiting: false,
                location,
                name: j.name.clone().unwrap_or_else(|| id.clone()),
            });
        }
        let Some(mine) = self.job.as_mut() else {
            return;
        };
        if mine.number != Some(j.job) && !(mine.number.is_none() && mine.id == id) {
            return;
        }
        mine.number = Some(j.job);
        mine.done = j.downloaded.max(0) as u64;
        mine.total = j.total.max(0) as u64;
        mine.converting = j.state == apps::State::Installing;
        match j.state {
            apps::State::Done => self.done(&id, Ok(())),
            apps::State::Failed => {
                self.done(&id, Err(j.error.unwrap_or_else(|| "it failed".into())))
            }
            _ => {}
        }
    }

    /// A job of this store's ended.
    fn done(&mut self, id: &str, r: Result<(), String>) {
        let Some(job) = self.job.take().filter(|j| j.id == id) else {
            return;
        };
        let (what, name) = (job.what, job.name);
        if let Err(e) = r {
            log::warn!("store: {what:?} {id}: {e}");
            // An install's failure the system said (Home's notification),
            // unless it never started.
            if what == Do::Remove || job.number.is_none() {
                let verb = match what {
                    Do::Update => "update",
                    Do::Remove => "remove",
                    _ => "install",
                };
                let text = if matte_settings::error_details() {
                    format!("Couldn't {verb} {name}: {e}")
                } else {
                    format!("Couldn't {verb} {name}. Try again later.")
                };
                self.app.notify(text, Tone::Warning);
            }
            return;
        }
        log::info!("store: {what:?} {id}: done");
        self.app.system(SystemRequest::ReloadApps);
        match (what, &job.location) {
            (Do::Remove, _) | (_, None) => {
                self.origin.remove(id);
            }
            (_, Some(loc)) => {
                self.origin.insert(id.to_string(), loc.clone());
            }
        }
        self.save_origin();
        if what == Do::Remove {
            if matches!(self.screen, Screen::Unlisted(_)) {
                self.screen = Screen::Grid;
            }
            self.app.flash(format!("{name} was removed"), Tone::Success);
        }
    }

    /// The tile an installed app draws on Home: its manifest's, its
    /// banner made for `size` (logical pixels).
    fn installed_tile(&self, a: &AppInfo, size: (f32, f32)) -> Option<CardData> {
        let px = matte_picture::px(size, self.scale());
        self.tiles
            .borrow_mut()
            .entry((a.dir.clone(), px))
            .or_insert_with(|| {
                let m = matte_app::manifest::load(Path::new(&a.dir)).ok()?;
                // Its banner.
                let picture = std::fs::read(&m.banner)
                    .ok()
                    .and_then(|b| fetch::picture(&b, px).ok())
                    .map(matte_picture::rgba_image);
                Some(CardData {
                    color: slint::Color::from_argb_encoded(0xFF00_0000 | m.color),
                    // Its banner, else its colour and two letters.
                    icon: SharedString::default(),
                    mono: m.mono.into(),
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                    ..Default::default()
                })
            })
            .clone()
    }

    /// An app's tile: the repository's picture, or the installed app's
    /// banner, or its colour and two letters. Pictures made for `size`.
    fn tile(&self, a: &StoreApp, size: (f32, f32)) -> CardData {
        if let Some(p) = self.picture(a.icon.as_deref(), size) {
            return CardData {
                color: rgb(&a.color),
                picture: p,
                has_picture: true,
                ..Default::default()
            };
        }
        if let Some(t) = self
            .installed(&a.id)
            .and_then(|i| self.installed_tile(i, size))
        {
            return t;
        }
        CardData {
            color: rgb(&a.color),
            mono: a.mono.as_str().into(),
            ..Default::default()
        }
    }

    /// How an app is, in a word, and its tone (0 neutral, 1 success,
    /// 2 warning, 3 accent).
    fn badge(&self, loc: &str, a: &StoreApp) -> (String, i32) {
        if let Some(j) = self.job.as_ref().filter(|j| j.id == a.id) {
            let pct = j.done * 100 / j.total.max(1);
            return match j.what {
                Do::Remove => ("Removing…".into(), 3),
                Do::Update => (format!("Updating · {pct}%"), 3),
                _ => (format!("Installing · {pct}%"), 3),
            };
        }
        if self.installed.is_none() {
            return (String::new(), 0);
        }
        let release = self.found(loc, &a.id);
        match self.installed(&a.id) {
            Some(i) if i.source == AppSource::System => ("Part of the system".into(), 1),
            Some(_) if !self.from(&a.id, loc) => {
                let other = self
                    .origin
                    .get(&a.id)
                    .and_then(|o| self.repo(o))
                    .map(|r| r.name())
                    .unwrap_or_default();
                (format!("Installed from {other}"), 0)
            }
            Some(i) if release.is_some_and(|r| repo::older(&i.version, &r.version)) => {
                ("Update available".into(), 2)
            }
            Some(_) => ("Installed".into(), 1),
            // Not installed: nothing to say, unless it can't be.
            None => match &a.min_os {
                Some(m) if too_old(m) => (format!("Needs Matte {m}"), 2),
                _ => (String::new(), 0),
            },
        }
    }

    fn progress(&self, id: &str) -> f32 {
        match self.job.as_ref().filter(|j| j.id == id) {
            Some(j) if j.what != Do::Remove => j.done as f32 / j.total.max(1) as f32,
            _ => -1.0,
        }
    }

    /// Push the state to the window.
    fn sync(&mut self) {
        if self.scale() != self.pictures_scale {
            self.rescale_pictures();
        }
        let why = |e: &str| matte_settings::why(e);
        let Some(ui) = self.ui.upgrade() else { return };
        let icons = ui.global::<Icons>();
        let items = self.items();
        // The same app in two repositories: say which is which.
        let twice = |id: &str| {
            items
                .iter()
                .filter(|i| matches!(i, Item::App(_, a) if a.id == id))
                .count()
                > 1
        };
        let cards: Vec<CardData> = items
            .iter()
            .map(|item| match item {
                Item::App(loc, a) => {
                    let (badge, badge_tone) = self.badge(loc, a);
                    let repo_name = self.repo(loc).map(|r| r.name()).unwrap_or_default();
                    CardData {
                        name: a.name.as_str().into(),
                        summary: if twice(&a.id) {
                            format!("{} · {repo_name}", a.summary)
                        } else {
                            a.summary.clone()
                        }
                        .into(),
                        badge: badge.into(),
                        badge_tone,
                        progress: self.progress(&a.id),
                        ..self.tile(a, GRID_TILE)
                    }
                }
                Item::Unlisted(id) => {
                    let i = self.installed(id);
                    CardData {
                        name: i.map(|i| i.name.clone()).unwrap_or(id.clone()).into(),
                        summary: "Its repository doesn't list it any more".into(),
                        badge: "Installed".into(),
                        badge_tone: 1,
                        progress: -1.0,
                        ..i.and_then(|i| self.installed_tile(i, GRID_TILE))
                            .unwrap_or_default()
                    }
                }
            })
            .collect();
        update_model(&self.m_cards, cards.clone());
        ui.set_focused(if self.head.is_some() {
            -1
        } else {
            self.focus as i32
        });
        ui.set_search_focused(self.head == Some(Head::Search));
        ui.set_settings_focused(self.head == Some(Head::Settings));
        ui.set_query(self.query.as_str().into());
        let searching = !self.query.is_empty();
        let n_apps = items.iter().filter(|i| matches!(i, Item::App(..))).count();
        let n_installed = self
            .installed
            .iter()
            .flatten()
            .filter(|a| a.source != AppSource::System)
            .count();
        // Nothing read yet: no count rather than "0 apps".
        let loading = n_apps == 0 && self.repos.iter().any(|r| r.loading);
        ui.set_subtitle(
            if loading {
                String::new()
            } else if searching {
                let n = self.repos.iter().filter(|r| r.index.is_some()).count();
                format!(
                    "{} for “{}”  ·  in {}",
                    match n_apps {
                        1 => "1 app".to_string(),
                        n => format!("{n} apps"),
                    },
                    self.query,
                    match n {
                        1 => "1 repository".to_string(),
                        n => format!("{n} repositories"),
                    }
                )
            } else {
                format!(
                    "{}  ·  {n_installed} installed",
                    match n_apps {
                        1 => "1 app".to_string(),
                        n => format!("{n} apps"),
                    }
                )
            }
            .into(),
        );
        ui.set_loading(loading);
        ui.set_empty_text(
            if n_apps > 0 {
                String::new()
            } else if searching && !loading {
                format!(
                    "No app matches “{}”. Back shows every app again.",
                    self.query
                )
            } else if self.repos.iter().any(|r| r.loading) {
                "Reading the repositories…".into()
            } else if let Some(r) = self.repos.iter().find(|r| r.error.is_some()) {
                format!(
                    "{} can't be read{}. Try again later.",
                    r.name(),
                    why(r.error.as_deref().unwrap_or_default())
                )
            } else {
                "No repository lists an app yet. Add one in Settings, at the top right.".into()
            }
            .into(),
        );

        let rows: Vec<RepoRow> = self
            .repos
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let (detail, tone) = match (&r.index, &r.error) {
                    _ if r.loading && r.index.is_none() => ("Reading…".to_string(), 0),
                    (None, Some(e)) => (format!("Can't be read{}", why(e)), 2),
                    (Some(_), Some(e)) => (
                        format!("Couldn't refresh{}: showing the copy kept", why(e)),
                        2,
                    ),
                    (Some(ix), None) => {
                        let n = match ix.apps.len() {
                            1 => "1 app".to_string(),
                            n => format!("{n} apps"),
                        };
                        match ix.skipped.first() {
                            Some(s) => (format!("{n} · {} skipped{}", ix.skipped.len(), why(s)), 2),
                            None => (n, 0),
                        }
                    }
                    (None, None) => (String::new(), 0),
                };
                let who = if r.builtin {
                    "comes with Matte"
                } else {
                    "added by you"
                };
                let title = if self.confirm && self.row == i && !r.builtin {
                    format!("Remove {}? OK again", r.name())
                } else {
                    format!("{}  ·  {}  ·  {who}", r.name(), r.location)
                };
                RepoRow {
                    title: title.into(),
                    detail: detail.into(),
                    tone,
                    add: false,
                    busy: r.loading,
                }
            })
            .chain(self.accounts.iter().enumerate().map(|(i, (host, user))| {
                let row = self.repos.len() + i;
                RepoRow {
                    title: if self.confirm && self.row == row {
                        format!("Sign out of {host}? OK again")
                    } else {
                        format!("{host}  ·  signed in")
                    }
                    .into(),
                    detail: if user.is_empty() {
                        "With a token".to_string()
                    } else {
                        format!("As {user}")
                    }
                    .into(),
                    tone: 0,
                    add: false,
                    busy: false,
                }
            }))
            .chain(std::iter::once(RepoRow {
                title: "Add a repository".into(),
                detail: "owner/repository on GitHub, or an https link to a matte-repo.toml".into(),
                tone: 0,
                add: true,
                busy: false,
            }))
            .chain(std::iter::once(RepoRow {
                title: "Sign in".into(),
                detail: "For private repositories and registries".into(),
                tone: 0,
                add: true,
                busy: false,
            }))
            .collect();
        update_model(&self.m_repos, rows);
        ui.set_repo_row(self.row as i32);

        ui.set_screen(match self.screen {
            Screen::Grid => 0,
            Screen::App(..) | Screen::Unlisted(_) => 1,
            Screen::Settings => 2,
        });
        ui.set_button(self.button as i32);

        let mut facts: Vec<String> = Vec::new();
        let (mut status, mut tone) = (String::new(), 0);
        let mut warning = String::new();
        let mut shots = Vec::new();
        let mut permissions: Option<Vec<PermissionRow>> = None;
        let mut official = false;
        let (name, summary, description, source, tile, id, offered) = match self.screen.clone() {
            Screen::App(loc, id) => {
                let Some(a) = self.store_app(&loc, &id) else {
                    self.screen = Screen::Grid;
                    return self.sync();
                };
                let repo_name = self.repo(&loc).map(|r| r.name()).unwrap_or_default();
                let release = self.release(&loc, &id).cloned();
                let i = self.installed(&id).cloned();
                if let Some(Lookup::Found(r)) = &release {
                    facts.push(format!("Version {}", r.version));
                    // Its size is on Install and Update.
                    if matches!(a.source, Source::Oci(_)) {
                        permissions = Some(
                            r.permissions
                                .iter()
                                .map(|p| permission(p, &icons))
                                .collect(),
                        );
                    }
                }
                facts.extend(a.categories.iter().map(|c| {
                    let mut c = c.chars();
                    c.next()
                        .map(|f| f.to_uppercase().chain(c).collect())
                        .unwrap_or_default()
                }));
                // Matte's own repositories show as a blue seal by the name.
                if self.repo(&loc).is_some_and(|r| r.builtin) {
                    official = true;
                } else {
                    facts.push(format!("From {repo_name}"));
                }
                (status, tone) = match (&i, &release) {
                    (Some(i), _) if i.source == AppSource::System => {
                        ("Part of the system".into(), 1)
                    }
                    (Some(_), _) if !self.from(&id, &loc) => (
                        format!("Installed from another repository: its updates come from there"),
                        0,
                    ),
                    (Some(i), Some(Lookup::Found(r))) if repo::older(&i.version, &r.version) => (
                        format!(
                            "Version {} is out  ·  {} is installed",
                            r.version, i.version
                        ),
                        2,
                    ),
                    (Some(i), Some(Lookup::Failed(e))) => (
                        format!(
                            "Version {} is installed  ·  couldn't look for updates{}",
                            i.version,
                            why(e)
                        ),
                        2,
                    ),
                    (Some(i), Some(Lookup::Looking)) => (
                        format!(
                            "Version {} is installed  ·  looking for updates…",
                            i.version
                        ),
                        0,
                    ),
                    (Some(i), _) => (
                        format!("Version {} is installed and up to date", i.version),
                        1,
                    ),
                    (None, _) if matches!(a.source, Source::Unavailable(_)) => {
                        let Source::Unavailable(why) = &a.source else {
                            unreachable!()
                        };
                        (format!("Can't be installed. {why}"), 2)
                    }
                    (None, _)
                        if a.min_os
                            .as_deref()
                            .is_some_and(too_old) =>
                    {
                        (
                            format!(
                                "Needs Matte {} or later: this is {OS_VERSION}",
                                a.min_os.clone().unwrap_or_default()
                            ),
                            2,
                        )
                    }
                    (None, Some(Lookup::Looking) | None) => {
                        ("Looking for its latest release…".into(), 0)
                    }
                    (None, Some(Lookup::Failed(e))) => (format!("Can't install it{}", why(e)), 2),
                    (None, Some(Lookup::Found(_))) => (String::new(), 0),
                };
                // The repositories that come with Matte are its own: no
                // warning for their apps.
                let official = self.repo(&loc).is_some_and(|r| r.builtin);
                if i.is_none() && !official {
                    warning = match &a.source {
                        Source::Oci(_) => format!(
                            "Matte doesn't review the apps of repositories. This one is signed by {}, as {repo_name} says, \
                             and runs in its own sandbox: it reaches only what its permissions below allow.",
                            a.source.maker()
                        ),
                        Source::Unavailable(_) => String::new(),
                    };
                }
                shots = a
                    .screenshots
                    .iter()
                    .take(2)
                    .filter_map(|u| self.picture(Some(u), SHOT))
                    .collect();
                let offered = self.found(&loc, &id).map_or(0, |r| r.size);
                (
                    a.name.clone(),
                    a.summary.clone(),
                    a.description.clone(),
                    a.source.place(),
                    self.tile(&a, PAGE_TILE),
                    id,
                    offered,
                )
            }
            Screen::Unlisted(id) => {
                let i = self.installed(&id).cloned();
                let loc = self.origin.get(&id).cloned().unwrap_or_default();
                if let Some(i) = &i {
                    facts.push(format!("Version {}", i.version));
                    status =
                        "Installed  ·  no updates: its repository doesn't list it any more".into();
                }
                let tile = i
                    .as_ref()
                    .and_then(|i| self.installed_tile(i, PAGE_TILE))
                    .unwrap_or_default();
                (
                    i.map(|i| i.name).unwrap_or(id.clone()),
                    format!("Installed from {loc}"),
                    String::new(),
                    String::new(),
                    tile,
                    id,
                    0,
                )
            }
            Screen::Grid | Screen::Settings => return,
        };
        let mut progress = -1.0;
        // Under way with nothing to measure: the bar sweeps.
        let mut busy = false;
        if let Some(j) = self.job.clone() {
            if j.id == id {
                busy = j.what == Do::Remove || j.converting || j.number.is_none();
                status = match j.what {
                    Do::Remove => "Removing…".into(),
                    _ if j.waiting => "Looking for its latest release…".into(),
                    _ if j.converting => "Installing…".into(),
                    _ if j.number.is_none() => "Asking the system…".into(),
                    _ => format!("Downloading  ·  {} of {}", size(j.done), size(j.total)),
                };
                tone = 0;
                progress = if j.what == Do::Remove {
                    -1.0
                } else {
                    self.progress(&id)
                };
            } else {
                status = "Wait until the other app is installed".into();
                tone = 0;
            }
        }
        ui.set_name(name.into());
        ui.set_official(official);
        ui.set_summary(summary.into());
        update_model(
            &self.m_facts,
            facts.into_iter().map(SharedString::from).collect(),
        );
        ui.set_description(description.into());
        ui.set_source(source.into());
        ui.set_warning(warning.into());
        ui.set_tile(tile);
        ui.set_status(status.into());
        ui.set_status_tone(tone);
        ui.set_progress(progress);
        ui.set_busy(busy);
        update_model(&self.m_shots, shots);
        ui.set_permissions_known(permissions.is_some());
        update_model(&self.m_perms, permissions.unwrap_or_default());
        let buttons: Vec<ButtonData> = self
            .actions()
            .iter()
            .map(|d| match d {
                Do::Install => ButtonData {
                    label: "Install".into(),
                    value: size(offered).into(),
                    icon: icons.get_download(),
                    danger: false,
                },
                Do::Update => ButtonData {
                    label: "Update".into(),
                    value: size(offered).into(),
                    icon: icons.get_restart(),
                    danger: false,
                },
                Do::Open => ButtonData {
                    label: "Open".into(),
                    icon: icons.get_play(),
                    ..Default::default()
                },
                // An icon alone, in red: it asks before uninstalling.
                Do::Uninstall => ButtonData {
                    icon: icons.get_trash(),
                    danger: true,
                    ..Default::default()
                },
                Do::Remove => ButtonData::default(),
            })
            .collect();
        update_model(&self.m_buttons, buttons);
        ui.set_dialog(self.dialog.is_some());
        ui.set_dialog_focus(self.dialog.unwrap_or(0) as i32);
        ui.set_dialog_title(format!("Uninstall {}?", ui.get_name()).into());
    }
}
