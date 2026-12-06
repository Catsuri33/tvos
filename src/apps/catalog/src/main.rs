//! Catalogue: the apps that don't come with TV OS, to install, update and
//! remove. A system app (decisions 0022 and 0028).
//!
//! What it offers is policy/catalog.toml, on the read-only root: each app
//! at one version, with its package's URL, size and SHA-256. What is
//! installed comes from the shell (the system API's `Apps` news). The
//! download and the unpacking run on a thread (`install`); once an app is
//! in place, the shell is asked to read the apps' folders again, and Home
//! shows it.

mod install;

slint::include_modules!();

use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use tvos_app::{Action, App, AppInfo, AppSource, Event, SystemEvent, SystemRequest, Tone};
use tvos_policy::{AppsPolicy, CatalogApp, CatalogPolicy};

/// What the focused app's page offers.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Do {
    Install,
    Update,
    Remove,
}

/// An install, update or removal under way.
#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: String,
    what: Do,
}

struct Catalog {
    app: App,
    ui: slint::Weak<CatalogWindow>,
    /// catalog.toml, or why it couldn't be read.
    offered: Result<Vec<CatalogApp>, String>,
    /// Where apps are installed, if the policy has such a folder.
    apps_dir: Option<PathBuf>,
    /// Every app the shell knows (`None` until it said).
    installed: Option<Vec<AppInfo>>,
    /// Focus: the app in the list, whether it is on the page's actions, and
    /// which.
    focus: usize,
    on_page: bool,
    action: usize,
    /// Remove was pressed once: OK again removes.
    confirm: bool,
    job: Option<Job>,
    m_apps: Rc<VecModel<NavEntry>>,
    m_actions: Rc<VecModel<SettingRow>>,
}

thread_local! {
    static CATALOG: RefCell<Option<Catalog>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Catalog)) {
    CATALOG.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            f(s);
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
fn later(f: impl FnOnce(&mut Catalog) + Send + 'static) {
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
    let ui = CatalogWindow::new().expect("window");
    ui.set_reduce_motion(app.preferences().reduce_motion);
    let m_apps = Rc::new(VecModel::default());
    let m_actions = Rc::new(VecModel::default());
    ui.set_apps(ModelRc::from(m_apps.clone()));
    ui.set_actions(ModelRc::from(m_actions.clone()));
    let offered = CatalogPolicy::load().map(|c| c.apps).map_err(|e| {
        log::error!("{e}");
        e.to_string()
    });
    let apps_dir = AppsPolicy::load().ok().and_then(|p| p.install_dir());
    let catalog = Catalog {
        app: app.clone(),
        ui: ui.as_weak(),
        offered,
        apps_dir,
        installed: None,
        focus: 0,
        on_page: false,
        action: 0,
        confirm: false,
        job: None,
        m_apps,
        m_actions,
    };
    CATALOG.with(|s| *s.borrow_mut() = Some(catalog));
    app.on_event(|e| with(|c| c.event(e)));
    if tvos_app::headless() {
        // For screenshots and tests, without a shell: `installed:<id>@<version>`
        // says an app is installed, `busy:<id>` that it is being installed.
        app.on_script_step(|step| {
            if let Some(spec) = step.strip_prefix("installed:") {
                let (id, version) = spec.split_once('@').unwrap_or((spec, "1"));
                with(|c| {
                    let mut apps = c.installed.clone().unwrap_or_default();
                    apps.push(info(id, version));
                    c.installed = Some(apps);
                });
                return true;
            }
            if let Some(id) = step.strip_prefix("busy:") {
                with(|c| {
                    c.job = Some(Job {
                        id: id.into(),
                        what: Do::Install,
                    })
                });
                return true;
            }
            false
        });
        with(|c| {
            if c.installed.is_none() {
                c.installed = Some(Vec::new());
            }
        });
    } else {
        app.system(SystemRequest::Subscribe);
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
        source: AppSource::Installed,
        dir: format!("/data/apps/{id}"),
        handles: vec![],
        default_for: vec![],
        running: false,
        channels: 0,
        error: None,
    }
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

impl Catalog {
    fn offered(&self) -> &[CatalogApp] {
        self.offered.as_deref().unwrap_or(&[])
    }

    fn focused(&self) -> Option<&CatalogApp> {
        self.offered().get(self.focus)
    }

    /// The app of the catalogue as the system has it, if it does.
    fn installed(&self, id: &str) -> Option<&AppInfo> {
        self.installed
            .as_ref()?
            .iter()
            .find(|a| a.id == id && a.error.is_none())
    }

    /// What the focused app's page offers, in order.
    fn actions(&self) -> Vec<Do> {
        let Some(a) = self.focused() else {
            return vec![];
        };
        if self.job.is_some() || self.installed.is_none() {
            return vec![];
        }
        match self.installed(&a.id) {
            None => vec![Do::Install],
            Some(i) if i.source == AppSource::System => vec![],
            Some(i) if i.version != a.version => vec![Do::Update, Do::Remove],
            Some(_) => vec![Do::Remove],
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Action { action, .. } => self.on_action(action),
            Event::System(SystemEvent::Apps { apps }) => self.installed = Some(apps),
            Event::Preferences(p) => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_reduce_motion(p.reduce_motion);
                }
            }
            _ => {}
        }
        self.clamp();
    }

    fn on_action(&mut self, action: Action) {
        if !matches!(action, Action::Ok) {
            self.confirm = false;
        }
        if !self.on_page {
            match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    if let Some(i) = tvos_app::step(self.focus, self.offered().len(), d) {
                        self.focus = i;
                        self.action = 0;
                    }
                }
                Action::Right | Action::Ok if !self.actions().is_empty() => self.on_page = true,
                Action::Back => self.app.close(),
                _ => {}
            }
        } else {
            match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    if let Some(i) = tvos_app::step(self.action, self.actions().len(), d) {
                        self.action = i;
                    }
                }
                Action::Ok => {
                    if let Some(what) = self.actions().get(self.action).copied() {
                        self.start(what);
                    }
                }
                Action::Left | Action::Back => self.on_page = false,
                _ => {}
            }
        }
    }

    fn clamp(&mut self) {
        self.focus = self.focus.min(self.offered().len().saturating_sub(1));
        let n = self.actions().len();
        self.action = self.action.min(n.saturating_sub(1));
        if n == 0 {
            self.on_page = false;
        }
    }

    /// Install, update or remove the focused app.
    fn start(&mut self, what: Do) {
        let Some(a) = self.focused().cloned() else {
            return;
        };
        let Some(apps_dir) = self.apps_dir.clone() else {
            self.app.flash(
                "This system has no folder for installed apps",
                Tone::Warning,
            );
            return;
        };
        let installed = self.installed(&a.id).cloned();
        if installed.as_ref().is_some_and(|i| i.running) {
            self.app
                .flash(format!("Close {} first", a.name), Tone::Info);
            return;
        }
        if what == Do::Remove && !self.confirm {
            self.confirm = true;
            return;
        }
        self.confirm = false;
        self.job = Some(Job {
            id: a.id.clone(),
            what,
        });
        self.on_page = false;
        log::info!("catalog: {what:?} {} {}", a.id, a.version);
        if tvos_app::headless() {
            return; // never a download without a shell
        }
        let current = installed.map(|i| PathBuf::from(i.dir));
        std::thread::Builder::new()
            .name("install".into())
            .spawn(move || {
                let r = match what {
                    Do::Install | Do::Update => install::download(&a)
                        .and_then(|p| install::install(&a, &p, &apps_dir, current.as_deref()))
                        .map(|_| ()),
                    Do::Remove => match &current {
                        Some(dir) => {
                            install::remove(&a.id, dir, &apps_dir, &tvos_settings::data_dir())
                        }
                        None => Ok(()),
                    },
                };
                later(move |c| c.done(a, what, r));
            })
            .expect("spawn");
    }

    fn done(&mut self, a: CatalogApp, what: Do, r: Result<(), install::Error>) {
        self.job = None;
        match r {
            Ok(()) => {
                log::info!("catalog: {what:?} {} {}: done", a.id, a.version);
                self.app.system(SystemRequest::ReloadApps);
                let text = match what {
                    Do::Install => format!("{} is installed: it's on Home", a.name),
                    Do::Update => format!("{} is up to date", a.name),
                    Do::Remove => format!("{} was removed", a.name),
                };
                self.app.flash(text, Tone::Success);
            }
            Err(e) => {
                log::warn!("catalog: {what:?} {} {}: {e}", a.id, a.version);
                let verb = match what {
                    Do::Install => "install",
                    Do::Update => "update",
                    Do::Remove => "remove",
                };
                self.app
                    .notify(format!("Couldn't {verb} {}: {e}", a.name), Tone::Warning);
            }
        }
    }

    /// Push the state to the window.
    fn sync(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let icons = ui.global::<Icons>();
        let icon = |name: Option<&str>| match name {
            Some("film") => icons.get_film(),
            Some("tv") => icons.get_tv(),
            Some("music") => icons.get_music(),
            Some("photos") => icons.get_photos(),
            Some("gamepad") => icons.get_gamepad(),
            Some("folder") => icons.get_folder(),
            Some("search") => icons.get_search(),
            _ => icons.get_grid(),
        };
        let apps: Vec<NavEntry> = self
            .offered()
            .iter()
            .map(|a| NavEntry {
                label: a.name.as_str().into(),
                icon: icon(a.icon.as_deref()),
            })
            .collect();
        update_model(&self.m_apps, apps);
        ui.set_selected(self.focus as i32);
        ui.set_on_page(self.on_page);
        ui.set_action(self.action as i32);

        let Some(a) = self.focused().cloned() else {
            ui.set_has_app(false);
            ui.set_empty_text(
                match &self.offered {
                    Err(e) => format!("The catalogue couldn't be read: {e}"),
                    Ok(_) => "There are no apps to install yet.".into(),
                }
                .into(),
            );
            update_model(&self.m_actions, vec![]);
            return;
        };
        ui.set_has_app(true);
        ui.set_name(a.name.as_str().into());
        ui.set_summary(a.summary.as_str().into());
        ui.set_details(
            format!(
                "Version {}  ·  {}  ·  {}  ·  {}",
                a.version,
                size(a.size),
                a.publisher,
                a.license
            )
            .into(),
        );
        ui.set_description(a.description.as_str().into());
        ui.set_homepage(a.homepage.as_str().into());
        ui.set_tile_color(slint::Color::from_rgb_u8(
            u8::from_str_radix(&a.color[1..3], 16).unwrap_or(0),
            u8::from_str_radix(&a.color[3..5], 16).unwrap_or(0),
            u8::from_str_radix(&a.color[5..7], 16).unwrap_or(0),
        ));
        ui.set_tile_mono(a.mono.as_str().into());
        ui.set_tile_icon(match a.icon.as_deref() {
            Some(_) => icon(a.icon.as_deref()),
            None => Default::default(),
        });

        let installed = self.installed(&a.id).cloned();
        // tone: 0 normal, 1 success, 2 warning (as ListRow).
        let (status, tone) = match (&self.job, &installed) {
            (Some(j), _) if j.id == a.id => (
                match j.what {
                    Do::Install => format!("Downloading and installing {}…", size(a.size)),
                    Do::Update => format!("Updating to {}…", a.version),
                    Do::Remove => "Removing…".into(),
                },
                0,
            ),
            _ if self.installed.is_none() => (String::new(), 0),
            (_, None) => ("Not installed".into(), 0),
            (_, Some(i)) if i.source == AppSource::System => ("Part of the system".into(), 1),
            (_, Some(i)) if i.version != a.version => (
                format!(
                    "Version {} installed  ·  {} available",
                    i.version, a.version
                ),
                2,
            ),
            (_, Some(_)) => ("Installed".into(), 1),
        };
        ui.set_status(status.into());
        ui.set_status_tone(tone);

        let rows: Vec<SettingRow> = self
            .actions()
            .iter()
            .map(|d| match d {
                Do::Install => SettingRow {
                    label: "Install".into(),
                    value: size(a.size).into(),
                    icon: icons.get_check(),
                    kind: 3,
                    ..Default::default()
                },
                Do::Update => SettingRow {
                    label: format!("Update to {}", a.version).into(),
                    value: size(a.size).into(),
                    icon: icons.get_restart(),
                    kind: 3,
                    ..Default::default()
                },
                Do::Remove => SettingRow {
                    label: if self.confirm {
                        "Press OK again to remove it and its data".into()
                    } else {
                        "Remove".into()
                    },
                    description: "Also removes what it keeps on the box: sign-ins and settings."
                        .into(),
                    icon: icons.get_alert(),
                    kind: 3,
                    tone: 3,
                    ..Default::default()
                },
            })
            .collect();
        update_model(&self.m_actions, rows);
    }
}
