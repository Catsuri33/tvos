//! Focus and navigation: a pure state machine.
//!
//! Every remote action goes through [`Nav::handle`], which updates focus and
//! returns the side effects to perform. The Slint views only *render* this
//! state, so all D-pad behaviour is defined, and tested, here.

use crate::keyboard;
use tvos_ipc::Action;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Splash,
    Home,
    AllApps,
    /// An app, full screen: it gets the actions (decision 0022).
    App,
    Player,
    /// Text entry with the system keyboard, for an app.
    Keyboard,
}

impl Screen {
    pub fn index(self) -> i32 {
        match self {
            Screen::Splash => 0,
            Screen::Home => 1,
            Screen::AllApps => 2,
            Screen::App => 3,
            Screen::Player => 4,
            Screen::Keyboard => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeZone {
    Top,
    Apps,
    /// The rows of what apps publish, under the apps.
    Rows,
    /// Watch, under the featured title: Left and Right go through the
    /// titles.
    Featured,
}

impl HomeZone {
    pub fn index(self) -> i32 {
        match self {
            HomeZone::Top => 0,
            HomeZone::Apps => 1,
            HomeZone::Rows => 2,
            HomeZone::Featured => 3,
        }
    }
}

pub const TOP_QUICK: usize = 0;
pub const TOP_SETTINGS: usize = 1;
pub const TOP_COUNT: usize = 2;

/// Quick settings layout: two tiles side by side, then a row of buttons:
/// power off, restart and sleep on the left, Settings on the right.
pub const QS_NETWORK: usize = 0;
pub const QS_AUDIO: usize = 1;
pub const QS_POWER_OFF: usize = 2;
pub const QS_RESTART: usize = 3;
pub const QS_SLEEP: usize = 4;
pub const QS_SETTINGS: usize = 5;

pub const ALL_APPS_COLUMNS: usize = 6;

/// Scroll steps of the player's Info and About panels (the panels clamp
/// to their content).
pub const PLAYER_INFO_MAX_SCROLL: usize = 12;

/// The player's buttons, left to right (decision 0026). About and
/// Chapters are there only when the app that plays gave them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerButton {
    About,
    Subtitles,
    Audio,
    Chapters,
    Info,
    /// Live TV behind live: back to it (no panel).
    Live,
}

impl PlayerButton {
    /// Its panel is a list to choose from (OK picks a row); the others
    /// only scroll.
    pub fn is_list(self) -> bool {
        matches!(self, Self::Subtitles | Self::Audio | Self::Chapters)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Power,
    /// "Keep this refresh rate?" after switching; reverts on its own.
    ConfirmMode,
    /// An app tile's options, after OK was held on it (decision 0023):
    /// on Home (`from_home`: Move, Remove from Home, Cancel) or in All apps
    /// (Add to Home or Remove from Home, Cancel; `on_home` says which).
    AppOptions {
        from_home: bool,
        on_home: bool,
    },
}

/// What was picked in an app tile's options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppChoice {
    /// Move it along Home's row.
    Move,
    /// Put it on Home, or take it off.
    ToggleHome,
}

/// Confirm dialog buttons. "Go back" is focused first: if the TV shows
/// nothing at the new rate, pressing OK blindly still gets the picture back.
pub const CONFIRM_KEEP: usize = 0;
pub const CONFIRM_REVERT: usize = 1;

/// Power dialog buttons, safe choice first.
pub const POWER_SLEEP: usize = 0;
pub const POWER_RESTART: usize = 1;
pub const POWER_OFF: usize = 2;
/// The last button is Cancel.
pub const POWER_COUNT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    pub kind: DialogKind,
    pub focus: usize,
}

/// Sizes of the lists the focus moves through. Supplied by the shell,
/// since they depend on data (apps installed, what they publish, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// App tiles on Home, including the trailing "All apps" tile.
    pub home_apps: usize,
    pub all_apps: usize,
    /// Cards in each of Home's content rows.
    pub home_rows: Vec<usize>,
    /// Featured titles on Home (Watch is there only with one).
    pub featured: usize,
    /// Options of the quick settings' audio output list (`false` =
    /// unavailable), while it is open.
    pub quick_audio: Vec<bool>,
    /// Notifications in the history.
    pub notifications: usize,
    /// The player's buttons on screen, left to right.
    pub player_buttons: Vec<PlayerButton>,
    /// Rows of the player's open list panel (audio, subtitles, chapters).
    pub player_rows: usize,
    /// The viewer is moving the playhead (decision 0030): OK seeks there,
    /// Back leaves it.
    pub scrubbing: bool,
    /// The player's controls are up and Back hides them (a title still
    /// opening has none to hide: Back leaves it).
    pub player_controls: bool,
    /// The on-screen keyboard's current rows (they change with the page).
    pub keyboard: Vec<Vec<keyboard::Cap>>,
    /// It shows the symbols: Back goes to the letters first.
    pub keyboard_symbols: bool,
    /// Live TV plays (decision 0034): the channels zapped through, and the
    /// one on.
    pub live: Option<(usize, usize)>,
    /// Live TV can be paused: whether it is paused or behind live (None:
    /// it can't be).
    pub live_shift: Option<bool>,
}

/// Side effects requested by navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Focus moved; nothing else to do (UI sounds aren't implemented).
    Moved,
    /// Launch app `i` of All apps' list.
    LaunchApp(usize),
    /// Launch app `i` of Home's row.
    LaunchHome(usize),
    /// An option of an app tile's (decision 0023).
    AppOption(AppChoice),
    /// Moving a tile on Home: one place left (-1) or right (1).
    MoveApp(i32),
    /// Moving ends: the new place kept (OK), or the old one back (Back).
    MoveDone(bool),
    /// An action for the app on screen.
    AppAction(Action),
    /// Open a URI with the app that handles it.
    OpenUri(&'static str),
    /// Left (-1) or Right (1) on Watch: the featured title before or after.
    FeaturedStep(i32),
    /// OK on Watch: open the featured title shown.
    Watch,
    /// OK on card `card` of Home's content row `row`.
    OpenCard {
        row: usize,
        card: usize,
    },
    /// Home: every app is left (and stopped).
    WentHome,
    /// OK on the Audio output tile: open its list of devices.
    QuickAudioOpen,
    /// Option `i` chosen in the quick settings' audio output list.
    QuickAudioChoose(usize),
    /// "Clear all" in the quick settings' notifications.
    ClearNotifications,
    /// Play if paused, pause if playing (OK, the Play/Pause key).
    PlayPause,
    /// The Play key: play (never pauses).
    Play,
    /// The Pause key: pause (never plays).
    Pause,
    /// Left or Right on the progress bar: move the playhead by this much
    /// (ms); the seek follows once the viewer stops (decision 0030).
    Seek(i64),
    /// OK while moving the playhead: seek there now.
    ScrubCommit,
    /// Back while moving the playhead: stay where it plays.
    ScrubCancel,
    StopPlayback,
    Sleep,
    Restart,
    Poweroff,
    /// The power button: sleep, power off or the power menu, as set.
    PowerButton,
    /// Show the player controls overlay.
    PlayerControls,
    /// Open this button's panel (the shell focuses the row in use,
    /// `open_player_panel`).
    PlayerPanel(PlayerButton),
    /// OK on row `i` of this button's list.
    PlayerPick(PlayerButton, usize),
    /// Live TV: the next channel (1) or the one before (-1).
    Zap(i32),
    /// Live TV: OK on channel `i` of the channel list.
    Tune(usize),
    Volume(i32),
    Mute,
    /// Answer to "Keep this refresh rate?" (Back and timeouts mean no).
    ConfirmMode(bool),
    /// OK on on-screen keyboard key (row, col).
    KeyPress(usize, usize),
    /// Back on the keyboard screen: leave without using the text.
    KeyboardCancel,
    /// Back on the on-screen keyboard's symbols: the letters again.
    KeyboardLetters,
    /// Back with the player's controls up: hide them, playing or paused.
    HideControls,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nav {
    pub screen: Screen,
    pub quick_open: bool,
    pub dialog: Option<Dialog>,
    pub home_zone: HomeZone,
    pub home_top: usize,
    pub home_app: usize,
    /// The focused app tile is being moved along Home's row.
    pub home_moving: bool,
    /// Focused card in Home's content rows: (row, card).
    pub home_card: (usize, usize),
    /// Focused tile in the All apps grid.
    pub all_apps: usize,
    pub quick: usize,
    /// The audio output list is open in quick settings, with this option
    /// focused.
    pub quick_audio: Option<usize>,
    /// Focus is in the quick settings' notifications: 0 = "Clear all",
    /// i + 1 = notification i (newest first).
    pub quick_notif: Option<usize>,
    /// Focus is on this player button; None: on the progress bar (Left
    /// and Right seek, OK plays or pauses).
    pub player_button: Option<PlayerButton>,
    /// The focused button's panel is open.
    pub player_panel: bool,
    /// In that panel: the focused row (lists) or the scroll step.
    pub player_row: usize,
    /// Live TV: the channel list is open over the picture, on this row.
    pub live_guide: Option<usize>,
    /// Focused on-screen keyboard key (row, col).
    pub keyboard_focus: (usize, usize),
    /// Screens to return to: Back out of an app, the player or the
    /// keyboard. One `App` here (and on screen) per app on the stack.
    back_stack: Vec<Screen>,
}

impl Default for Nav {
    fn default() -> Self {
        Self::new()
    }
}

fn step(index: usize, len: usize, delta: i32) -> Option<usize> {
    let next = index as i64 + delta as i64;
    (next >= 0 && (next as usize) < len).then_some(next as usize)
}

impl Nav {
    pub fn new() -> Self {
        Self {
            screen: Screen::Splash,
            quick_open: false,
            dialog: None,
            home_zone: HomeZone::Apps,
            home_top: TOP_QUICK,
            home_app: 0,
            home_moving: false,
            home_card: (0, 0),
            all_apps: 0,
            quick: QS_NETWORK,
            quick_audio: None,
            quick_notif: None,
            player_button: None,
            player_panel: false,
            player_row: 0,
            live_guide: None,
            keyboard_focus: (1, 0),
            back_stack: Vec::new(),
        }
    }

    /// Boot animation finished.
    pub fn splash_done(&mut self) {
        if self.screen == Screen::Splash {
            self.screen = Screen::Home;
        }
    }

    fn go(&mut self, to: Screen) {
        if self.screen != to {
            self.back_stack.push(self.screen);
            self.screen = to;
        }
    }

    fn go_back(&mut self) {
        self.screen = self.back_stack.pop().unwrap_or(Screen::Home);
    }

    /// Home key: back to Home with focus on the apps row, from anywhere.
    pub fn go_home(&mut self) {
        self.back_stack.clear();
        self.quick_open = false;
        self.dialog = None;
        self.screen = Screen::Home;
        self.home_zone = HomeZone::Apps;
        self.home_moving = false;
    }

    pub fn open_all_apps(&mut self) {
        self.quick_open = false;
        self.all_apps = 0;
        self.go(Screen::AllApps);
    }

    /// An app comes on screen, over what was there (another app too).
    pub fn open_app(&mut self) {
        self.quick_open = false;
        self.back_stack.push(self.screen);
        self.screen = Screen::App;
    }

    /// The app on screen is gone: back to what was under it.
    pub fn close_app(&mut self) {
        if self.screen == Screen::App {
            self.go_back();
        }
    }

    /// How many apps are on the stack (on screen or under it).
    pub fn apps_open(&self) -> usize {
        self.back_stack
            .iter()
            .chain(std::iter::once(&self.screen))
            .filter(|s| **s == Screen::App)
            .count()
    }

    /// Back to the `n`th app on the stack (0: the first opened), dropping
    /// whatever was opened over it.
    pub fn back_to_app(&mut self, n: usize) {
        let mut seen = 0;
        let mut all = std::mem::take(&mut self.back_stack);
        all.push(self.screen);
        for (i, s) in all.iter().enumerate() {
            if *s == Screen::App {
                if seen == n {
                    all.truncate(i + 1);
                    break;
                }
                seen += 1;
            }
        }
        self.screen = all.pop().unwrap_or(Screen::Home);
        self.back_stack = all;
    }

    /// Open the keyboard screen with focus on the first letter.
    pub fn open_keyboard(&mut self) {
        self.keyboard_focus = (1, 0);
        self.go(Screen::Keyboard);
    }

    /// Leave the keyboard screen (text submitted or cancelled).
    pub fn close_keyboard(&mut self) {
        if self.screen == Screen::Keyboard {
            self.go_back();
        }
    }

    /// Open a player button's panel, on `row`.
    pub fn open_player_panel(&mut self, button: PlayerButton, row: usize) {
        self.player_button = Some(button);
        self.player_panel = true;
        self.player_row = row;
    }

    /// Back to the button the panel belongs to.
    pub fn close_player_panel(&mut self) {
        self.player_panel = false;
        self.player_row = 0;
    }

    pub fn open_player(&mut self) {
        self.quick_open = false;
        self.player_button = None;
        self.live_guide = None;
        self.close_player_panel();
        self.go(Screen::Player);
    }

    pub fn leave_player(&mut self) {
        self.live_guide = None;
        if self.screen == Screen::Player {
            self.go_back();
        }
    }

    /// Open quick settings with focus on the first tile.
    pub fn open_quick(&mut self) {
        self.quick_open = true;
        self.quick = QS_NETWORK;
        self.quick_audio = None;
        self.quick_notif = None;
    }

    /// Home held (decision 0025): quick settings over whatever is on
    /// screen, the player and apps included. A dialog closes, a tile being
    /// moved goes back to its place.
    pub fn home_held(&mut self) -> Vec<Effect> {
        if self.screen == Screen::Splash {
            return vec![];
        }
        self.dialog = None;
        let moving = std::mem::take(&mut self.home_moving);
        self.open_quick();
        vec![if moving {
            Effect::MoveDone(false)
        } else {
            Effect::Moved
        }]
    }

    /// Open the audio output list in quick settings, focus on `focus`.
    pub fn open_quick_audio(&mut self, focus: usize) {
        self.quick_audio = Some(focus);
    }

    pub fn open_power_dialog(&mut self) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Power,
            focus: POWER_SLEEP,
        });
    }

    /// Keep focus valid after list sizes change (e.g. a network disappears).
    pub fn clamp(&mut self, c: &Counts) {
        let clamp = |i: &mut usize, len: usize| *i = (*i).min(len.saturating_sub(1));
        // A button that went (the title changed): back to the progress bar.
        if self
            .player_button
            .is_some_and(|b| !c.player_buttons.contains(&b))
        {
            self.player_button = None;
            self.close_player_panel();
        }
        if self.player_panel && self.player_button.is_some_and(PlayerButton::is_list) {
            clamp(&mut self.player_row, c.player_rows);
        }
        match c.live {
            Some((n, _)) if n > 0 => {
                if let Some(i) = self.live_guide.as_mut() {
                    clamp(i, n);
                }
            }
            _ => self.live_guide = None,
        }
        clamp(&mut self.home_app, c.home_apps);
        clamp(&mut self.all_apps, c.all_apps);
        if c.featured == 0 && self.home_zone == HomeZone::Featured {
            self.home_zone = HomeZone::Apps;
        }
        let rows = c.home_rows.len();
        if rows == 0 {
            self.home_card = (0, 0);
            if self.home_zone == HomeZone::Rows {
                self.home_zone = HomeZone::Apps;
            }
        } else {
            let row = self.home_card.0.min(rows - 1);
            self.home_card = (
                row,
                self.home_card.1.min(c.home_rows[row].saturating_sub(1)),
            );
        }
    }

    pub fn handle(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        // Global keys first.
        match action {
            Action::Home => {
                // Leaving the player stops what plays, as Back does; the
                // apps are left too.
                let playing = self.screen == Screen::Player;
                self.go_home();
                return if playing {
                    vec![Effect::StopPlayback, Effect::WentHome]
                } else {
                    vec![Effect::WentHome]
                };
            }
            Action::VolumeUp => return vec![Effect::Volume(1)],
            Action::VolumeDown => return vec![Effect::Volume(-1)],
            Action::Mute => return vec![Effect::Mute],
            // What it does is the viewer's setting (power_button).
            Action::Power => return vec![Effect::PowerButton],
            _ => {}
        }
        if self.screen == Screen::Splash {
            return vec![];
        }
        if let Some(d) = self.dialog {
            return self.handle_dialog(d, action);
        }
        if self.home_moving && self.screen == Screen::Home {
            return self.handle_moving(action, c);
        }
        if self.quick_open {
            return self.handle_quick(action, c);
        }
        // Menu opens quick settings over any screen except the player,
        // where it goes to the player's buttons instead.
        if action == Action::Menu && self.screen != Screen::Player {
            self.open_quick();
            return vec![Effect::Moved];
        }
        match self.screen {
            Screen::Splash => vec![],
            Screen::Home => self.handle_home(action, c),
            Screen::AllApps => self.handle_all_apps(action, c),
            Screen::App => vec![Effect::AppAction(action)],
            Screen::Player => self.handle_player(action, c),
            Screen::Keyboard => self.handle_keyboard(action, c),
        }
    }

    fn handle_keyboard(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if c.keyboard.is_empty() {
            return vec![];
        }
        self.keyboard_focus = keyboard::clamp(&c.keyboard, self.keyboard_focus);
        let dir = match action {
            Action::Up => keyboard::Dir::Up,
            Action::Down => keyboard::Dir::Down,
            Action::Left => keyboard::Dir::Left,
            Action::Right => keyboard::Dir::Right,
            Action::Ok => {
                return vec![Effect::KeyPress(
                    self.keyboard_focus.0,
                    self.keyboard_focus.1,
                )]
            }
            Action::Back if c.keyboard_symbols => return vec![Effect::KeyboardLetters],
            Action::Back => {
                self.go_back();
                return vec![Effect::KeyboardCancel];
            }
            _ => return vec![],
        };
        match keyboard::step(&c.keyboard, self.keyboard_focus, dir) {
            Some(f) => {
                self.keyboard_focus = f;
                vec![Effect::Moved]
            }
            None => vec![],
        }
    }

    fn handle_dialog(&mut self, mut d: Dialog, action: Action) -> Vec<Effect> {
        let len = match d.kind {
            DialogKind::Power => POWER_COUNT,
            DialogKind::ConfirmMode => 2,
            DialogKind::AppOptions {
                from_home: true, ..
            } => 3,
            DialogKind::AppOptions {
                from_home: false, ..
            } => 2,
        };
        match action {
            Action::Up | Action::Down => {
                let delta = if action == Action::Up { -1 } else { 1 };
                match step(d.focus, len, delta) {
                    Some(i) => {
                        d.focus = i;
                        self.dialog = Some(d);
                        vec![Effect::Moved]
                    }
                    None => vec![],
                }
            }
            Action::Back => {
                self.dialog = None;
                match d.kind {
                    DialogKind::ConfirmMode => vec![Effect::ConfirmMode(false)],
                    _ => vec![Effect::Moved],
                }
            }
            Action::Ok if d.kind == DialogKind::ConfirmMode => {
                self.dialog = None;
                vec![Effect::ConfirmMode(d.focus == CONFIRM_KEEP)]
            }
            Action::Ok if matches!(d.kind, DialogKind::AppOptions { .. }) => {
                self.dialog = None;
                let from_home = matches!(
                    d.kind,
                    DialogKind::AppOptions {
                        from_home: true,
                        ..
                    }
                );
                match (from_home, d.focus) {
                    (true, 0) => {
                        self.home_moving = true;
                        vec![Effect::AppOption(AppChoice::Move)]
                    }
                    (true, 1) | (false, 0) => vec![Effect::AppOption(AppChoice::ToggleHome)],
                    _ => vec![Effect::Moved],
                }
            }
            Action::Ok => {
                self.dialog = None;
                match d.focus {
                    POWER_SLEEP => vec![Effect::Sleep],
                    POWER_RESTART => vec![Effect::Restart],
                    POWER_OFF => vec![Effect::Poweroff],
                    _ => vec![Effect::Moved],
                }
            }
            _ => vec![],
        }
    }

    fn handle_quick(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if let Some(f) = self.quick_audio {
            return match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    // Unavailable devices (not connected) are skipped.
                    let mut i = f as i64 + d as i64;
                    while i >= 0 && (i as usize) < c.quick_audio.len() && !c.quick_audio[i as usize]
                    {
                        i += d as i64;
                    }
                    if i >= 0 && (i as usize) < c.quick_audio.len() {
                        self.quick_audio = Some(i as usize);
                        vec![Effect::Moved]
                    } else {
                        vec![]
                    }
                }
                Action::Ok if c.quick_audio.get(f) == Some(&true) => {
                    self.quick_audio = None;
                    vec![Effect::QuickAudioChoose(f)]
                }
                Action::Back | Action::Left => {
                    self.quick_audio = None;
                    vec![Effect::Moved]
                }
                Action::Menu => {
                    self.quick_audio = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        // Between the tiles and the buttons: "Clear all", then the list.
        if let Some(f) = self.quick_notif {
            let n = c.notifications;
            return match action {
                Action::Up if f == 0 => {
                    self.quick_notif = None;
                    self.quick = QS_NETWORK;
                    vec![Effect::Moved]
                }
                Action::Up => {
                    self.quick_notif = Some(f - 1);
                    vec![Effect::Moved]
                }
                Action::Down if f < n => {
                    self.quick_notif = Some(f + 1);
                    vec![Effect::Moved]
                }
                Action::Down => {
                    self.quick_notif = None;
                    self.quick = QS_POWER_OFF;
                    vec![Effect::Moved]
                }
                Action::Ok if f == 0 => {
                    self.quick_notif = None;
                    self.quick = QS_NETWORK;
                    vec![Effect::ClearNotifications]
                }
                Action::Back | Action::Menu => {
                    self.quick_notif = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        let q = self.quick;
        let into_list = c.notifications > 0;
        match action {
            Action::Down if q < QS_POWER_OFF && into_list => {
                self.quick_notif = Some(0);
                return vec![Effect::Moved];
            }
            Action::Up if q >= QS_POWER_OFF && into_list => {
                self.quick_notif = Some(c.notifications);
                return vec![Effect::Moved];
            }
            _ => {}
        }
        let next = match action {
            Action::Left if q == QS_AUDIO || (QS_POWER_OFF + 1..=QS_SETTINGS).contains(&q) => {
                Some(q - 1)
            }
            Action::Right if q == QS_NETWORK || (QS_POWER_OFF..QS_SETTINGS).contains(&q) => {
                Some(q + 1)
            }
            Action::Up if q >= QS_POWER_OFF => Some(if q == QS_SETTINGS {
                QS_AUDIO
            } else {
                QS_NETWORK
            }),
            Action::Down if q == QS_NETWORK => Some(QS_POWER_OFF),
            Action::Down if q == QS_AUDIO => Some(QS_SETTINGS),
            _ => None,
        };
        if let Some(n) = next {
            self.quick = n;
            return vec![Effect::Moved];
        }
        match action {
            Action::Back | Action::Menu => {
                self.quick_open = false;
                vec![Effect::Moved]
            }
            Action::Ok => match q {
                QS_NETWORK => {
                    self.quick_open = false;
                    vec![Effect::OpenUri("settings:network")]
                }
                QS_AUDIO => vec![Effect::QuickAudioOpen],
                QS_POWER_OFF => vec![Effect::Poweroff],
                QS_RESTART => vec![Effect::Restart],
                QS_SLEEP => {
                    self.quick_open = false;
                    vec![Effect::Sleep]
                }
                _ => {
                    self.quick_open = false;
                    vec![Effect::OpenUri("settings:")]
                }
            },
            _ => vec![],
        }
    }

    fn handle_home(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        use HomeZone::*;
        let moved = vec![Effect::Moved];
        match (self.home_zone, action) {
            (Top, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_top, TOP_COUNT, d) {
                    Some(i) => {
                        self.home_top = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Top, Action::Down) => {
                self.home_zone = if c.featured > 0 { Featured } else { Apps };
                moved
            }
            (Featured, Action::Left | Action::Right) if c.featured > 1 => {
                vec![Effect::FeaturedStep(if action == Action::Left {
                    -1
                } else {
                    1
                })]
            }
            (Featured, Action::Up) => {
                self.home_zone = Top;
                moved
            }
            (Featured, Action::Down) => {
                self.home_zone = Apps;
                moved
            }
            (Featured, Action::Ok) => vec![Effect::Watch],
            (Top, Action::Ok) => match self.home_top {
                TOP_SETTINGS => vec![Effect::OpenUri("settings:")],
                _ => {
                    self.open_quick();
                    moved
                }
            },
            (Apps, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_app, c.home_apps, d) {
                    Some(i) => {
                        self.home_app = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Apps, Action::Up) => {
                self.home_zone = if c.featured > 0 { Featured } else { Top };
                moved
            }
            (Apps, Action::Down) if !c.home_rows.is_empty() => {
                self.home_zone = Rows;
                self.home_card = (0, 0);
                moved
            }
            (Rows, Action::Up) if self.home_card.0 == 0 => {
                self.home_zone = Apps;
                moved
            }
            (Rows, Action::Up | Action::Down) => {
                let d = if action == Action::Up { -1 } else { 1 };
                match step(self.home_card.0, c.home_rows.len(), d) {
                    Some(r) => {
                        // The same column, as far as the row goes.
                        self.home_card =
                            (r, self.home_card.1.min(c.home_rows[r].saturating_sub(1)));
                        moved
                    }
                    None => vec![],
                }
            }
            (Rows, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                let len = c.home_rows.get(self.home_card.0).copied().unwrap_or(0);
                match step(self.home_card.1, len, d) {
                    Some(i) => {
                        self.home_card.1 = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Rows, Action::Ok)
                if c.home_rows
                    .get(self.home_card.0)
                    .is_some_and(|&n| self.home_card.1 < n) =>
            {
                vec![Effect::OpenCard {
                    row: self.home_card.0,
                    card: self.home_card.1,
                }]
            }
            (Apps, Action::Ok) => {
                if self.home_app + 1 == c.home_apps {
                    self.open_all_apps();
                    moved
                } else {
                    vec![Effect::LaunchHome(self.home_app)]
                }
            }
            // Back on Home returns focus to the start of the apps row.
            (_, Action::Back) => {
                if self.home_zone == Apps && self.home_app == 0 {
                    vec![]
                } else {
                    self.home_zone = Apps;
                    self.home_app = 0;
                    moved
                }
            }
            _ => vec![],
        }
    }

    /// Moving a tile along Home's row: Left and Right move it (not past the
    /// All apps tile), OK keeps the new place, Back puts it back.
    fn handle_moving(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        match action {
            Action::Left | Action::Right => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_app, c.home_apps.saturating_sub(1), d) {
                    Some(i) => {
                        self.home_app = i;
                        vec![Effect::MoveApp(d)]
                    }
                    None => vec![],
                }
            }
            Action::Ok => {
                self.home_moving = false;
                vec![Effect::MoveDone(true)]
            }
            Action::Back => {
                self.home_moving = false;
                vec![Effect::MoveDone(false)]
            }
            _ => vec![],
        }
    }

    fn handle_all_apps(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        let i = self.all_apps;
        let next = match action {
            Action::Back => {
                self.go_back();
                return vec![Effect::Moved];
            }
            Action::Ok if i < c.all_apps => return vec![Effect::LaunchApp(i)],
            Action::Left if !i.is_multiple_of(ALL_APPS_COLUMNS) => Some(i - 1),
            Action::Right if i % ALL_APPS_COLUMNS < ALL_APPS_COLUMNS - 1 && i + 1 < c.all_apps => {
                Some(i + 1)
            }
            Action::Up => i.checked_sub(ALL_APPS_COLUMNS),
            Action::Down if i + ALL_APPS_COLUMNS < c.all_apps => Some(i + ALL_APPS_COLUMNS),
            // Partial last row: land on its last tile.
            Action::Down if (i / ALL_APPS_COLUMNS + 1) * ALL_APPS_COLUMNS < c.all_apps => {
                Some(c.all_apps - 1)
            }
            _ => None,
        };
        match next {
            Some(n) => {
                self.all_apps = n;
                vec![Effect::Moved]
            }
            None => vec![],
        }
    }

    /// Live TV in the player (decision 0034): the channel keys zap, OK and
    /// Guide open the channel list, Left, Right and Info bring the banner
    /// (the controls: what is on, what is next). A channel that can be
    /// paused (`shift`: Some, true while paused or behind live) takes the
    /// play and pause keys, and Left and Right move in what is kept, as for
    /// a file; OK plays or pauses while it isn't live, and seeks while
    /// moving. Up and Down are the player's (Up to its buttons: subtitles,
    /// audio, info), Back still stops. `None`: the player's own keys decide.
    fn handle_live(
        &mut self,
        action: Action,
        (channels, on): (usize, usize),
        shift: Option<bool>,
        scrubbing: bool,
    ) -> Option<Vec<Effect>> {
        if let Some(i) = self.live_guide {
            return Some(match action {
                Action::Up | Action::Down | Action::ChannelUp | Action::ChannelDown => {
                    let d = if matches!(action, Action::Up | Action::ChannelUp) {
                        -1
                    } else {
                        1
                    };
                    match step(i, channels, d) {
                        Some(n) => {
                            self.live_guide = Some(n);
                            vec![Effect::Moved]
                        }
                        None => vec![],
                    }
                }
                Action::Ok => {
                    self.live_guide = None;
                    vec![Effect::Tune(i)]
                }
                Action::Back | Action::Guide | Action::Menu => {
                    self.live_guide = None;
                    vec![Effect::Moved]
                }
                Action::Stop => vec![Effect::StopPlayback],
                _ => vec![],
            });
        }
        let open_guide = |nav: &mut Nav| {
            nav.player_button = None;
            nav.close_player_panel();
            nav.live_guide = Some(on.min(channels.saturating_sub(1)));
            vec![Effect::Moved]
        };
        match action {
            Action::ChannelUp => return Some(vec![Effect::Zap(1)]),
            Action::ChannelDown => return Some(vec![Effect::Zap(-1)]),
            Action::Guide if channels > 0 => return Some(open_guide(self)),
            _ => {}
        }
        if self.player_button.is_some() {
            return None;
        }
        Some(match action {
            Action::Ok | Action::Back if scrubbing => return None,
            Action::Ok if channels > 0 && shift != Some(true) => open_guide(self),
            Action::Ok
            | Action::Left
            | Action::Right
            | Action::PlayPause
            | Action::Play
            | Action::Pause
            | Action::Rewind
            | Action::FastForward
                if shift.is_some() =>
            {
                return None
            }
            Action::Left
            | Action::Right
            | Action::Info
            | Action::PlayPause
            | Action::Play
            | Action::Pause
            | Action::Rewind
            | Action::FastForward => vec![Effect::PlayerControls],
            _ => return None,
        })
    }

    /// The player (decision 0026). Three places: the progress bar (Left
    /// and Right move the playhead, which seeks once they stop, decision
    /// 0030; OK plays or pauses, or seeks now while moving), the buttons (Up from the bar;
    /// Left and Right move, OK opens a panel), and a button's panel (Up and
    /// Down choose or scroll, Left and Right go to the next button's panel,
    /// Back closes it). Play and pause keys work everywhere.
    fn handle_player(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if let Some(live) = c.live {
            if let Some(effects) = self.handle_live(action, live, c.live_shift, c.scrubbing) {
                return effects;
            }
        }
        match action {
            Action::PlayPause => return vec![Effect::PlayPause],
            Action::Play => return vec![Effect::Play],
            Action::Pause => return vec![Effect::Pause],
            _ => {}
        }
        let neighbour = |b: PlayerButton, d: i32| {
            let i = c.player_buttons.iter().position(|x| *x == b)?;
            step(i, c.player_buttons.len(), d).map(|n| c.player_buttons[n])
        };
        let Some(b) = self.player_button else {
            return match action {
                Action::Up | Action::Menu => {
                    self.player_button = c.player_buttons.first().copied();
                    vec![Effect::PlayerControls]
                }
                Action::Down => vec![Effect::PlayerControls],
                Action::Info if c.player_buttons.contains(&PlayerButton::Info) => {
                    vec![Effect::PlayerPanel(PlayerButton::Info)]
                }
                Action::Tracks if c.player_buttons.contains(&PlayerButton::Subtitles) => {
                    vec![Effect::PlayerPanel(PlayerButton::Subtitles)]
                }
                Action::Ok if c.scrubbing => vec![Effect::ScrubCommit],
                Action::Back if c.scrubbing => vec![Effect::ScrubCancel],
                Action::Back if c.player_controls => vec![Effect::HideControls],
                Action::Back | Action::Stop => vec![Effect::StopPlayback],
                Action::Ok => vec![Effect::PlayPause],
                Action::Left | Action::Rewind => vec![Effect::Seek(-10_000)],
                Action::Right | Action::FastForward => vec![Effect::Seek(30_000)],
                _ => vec![],
            };
        };
        if !self.player_panel {
            return match action {
                Action::Left | Action::Right => {
                    match neighbour(b, if action == Action::Left { -1 } else { 1 }) {
                        Some(n) => {
                            self.player_button = Some(n);
                            vec![Effect::Moved]
                        }
                        None => vec![],
                    }
                }
                Action::Ok => vec![Effect::PlayerPanel(b)],
                Action::Info if c.player_buttons.contains(&PlayerButton::Info) => {
                    vec![Effect::PlayerPanel(PlayerButton::Info)]
                }
                Action::Tracks if c.player_buttons.contains(&PlayerButton::Subtitles) => {
                    vec![Effect::PlayerPanel(PlayerButton::Subtitles)]
                }
                Action::Back if c.player_controls => {
                    self.player_button = None;
                    vec![Effect::HideControls]
                }
                Action::Down | Action::Back | Action::Menu => {
                    self.player_button = None;
                    vec![Effect::Moved]
                }
                Action::Stop => vec![Effect::StopPlayback],
                _ => vec![],
            };
        }
        let rows = if b.is_list() {
            c.player_rows
        } else {
            PLAYER_INFO_MAX_SCROLL + 1
        };
        match action {
            Action::Up | Action::Down => match step(
                self.player_row,
                rows,
                if action == Action::Up { -1 } else { 1 },
            ) {
                Some(i) => {
                    self.player_row = i;
                    vec![Effect::Moved]
                }
                None => vec![],
            },
            Action::Ok if b.is_list() && self.player_row < c.player_rows => {
                vec![Effect::PlayerPick(b, self.player_row)]
            }
            Action::Left | Action::Right => {
                match neighbour(b, if action == Action::Left { -1 } else { 1 }) {
                    // Go to live has no panel: its button, panels closed.
                    Some(PlayerButton::Live) => {
                        self.close_player_panel();
                        self.player_button = Some(PlayerButton::Live);
                        vec![Effect::Moved]
                    }
                    Some(n) => vec![Effect::PlayerPanel(n)],
                    None => vec![],
                }
            }
            // The key that opened it closes it too.
            Action::Back | Action::Menu => {
                self.close_player_panel();
                vec![Effect::Moved]
            }
            Action::Info if b == PlayerButton::Info => {
                self.close_player_panel();
                vec![Effect::Moved]
            }
            Action::Tracks if b == PlayerButton::Subtitles => {
                self.close_player_panel();
                vec![Effect::Moved]
            }
            Action::Info if c.player_buttons.contains(&PlayerButton::Info) => {
                vec![Effect::PlayerPanel(PlayerButton::Info)]
            }
            Action::Tracks if c.player_buttons.contains(&PlayerButton::Subtitles) => {
                vec![Effect::PlayerPanel(PlayerButton::Subtitles)]
            }
            Action::Stop => vec![Effect::StopPlayback],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> Counts {
        Counts {
            home_apps: 8,
            all_apps: 14,
            home_rows: vec![3, 1],
            featured: 0,
            quick_audio: vec![true, true, false, true],
            notifications: 3,
            player_buttons: vec![
                PlayerButton::About,
                PlayerButton::Subtitles,
                PlayerButton::Audio,
                PlayerButton::Chapters,
                PlayerButton::Info,
            ],
            player_rows: 4,
            scrubbing: false,
            player_controls: false,
            keyboard: keyboard::rows(keyboard::Page::Letters, false),
            keyboard_symbols: false,
            live: None,
            live_shift: None,
        }
    }

    fn booted() -> Nav {
        let mut n = Nav::new();
        n.splash_done();
        n
    }

    #[test]
    fn input_is_ignored_during_splash() {
        let mut n = Nav::new();
        assert!(n.handle(Action::Down, &counts()).is_empty());
        assert_eq!(n.screen, Screen::Splash);
    }

    #[test]
    fn watch_sits_between_the_top_and_the_apps_and_cycles_the_titles() {
        let c = Counts {
            featured: 3,
            ..counts()
        };
        let mut n = booted();
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Featured);
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::FeaturedStep(1)]);
        assert_eq!(n.handle(Action::Left, &c), vec![Effect::FeaturedStep(-1)]);
        assert_eq!(
            n.home_zone,
            HomeZone::Featured,
            "Left and Right stay on Watch"
        );
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Watch]);
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Top);
        n.handle(Action::Down, &c);
        assert_eq!(n.home_zone, HomeZone::Featured);
        n.handle(Action::Down, &c);
        assert_eq!(n.home_zone, HomeZone::Apps);
        // One title: nothing to cycle.
        n.handle(Action::Up, &c);
        let one = Counts {
            featured: 1,
            ..counts()
        };
        assert!(n.handle(Action::Right, &one).is_empty());
        // The titles went: back to the apps.
        n.clamp(&counts());
        assert_eq!(n.home_zone, HomeZone::Apps);
    }

    #[test]
    fn home_moves_between_zones() {
        let c = counts();
        let mut n = booted();
        assert_eq!(n.home_zone, HomeZone::Apps);
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Top);
        n.handle(Action::Right, &c);
        assert_eq!(n.home_top, TOP_SETTINGS);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::OpenUri("settings:")]);
        n.handle(Action::Down, &c);
        assert_eq!(n.home_zone, HomeZone::Apps);
    }

    #[test]
    fn edges_do_not_wrap() {
        let c = counts();
        let mut n = booted();
        assert!(n.handle(Action::Left, &c).is_empty());
        for _ in 0..20 {
            n.handle(Action::Right, &c);
        }
        assert_eq!(n.home_app, 7);
    }

    #[test]
    fn last_home_tile_opens_all_apps_and_back_returns() {
        let c = counts();
        let mut n = booted();
        n.home_app = 7;
        n.handle(Action::Ok, &c);
        assert_eq!(n.screen, Screen::AllApps);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchApp(0)]);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Home);
    }

    #[test]
    fn all_apps_grid() {
        let c = counts(); // 14 apps: rows of 6, 6, 2
        let mut n = booted();
        n.open_all_apps();
        n.handle(Action::Down, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.all_apps, 7);
        n.handle(Action::Down, &c);
        assert_eq!(n.all_apps, 13);
        n.handle(Action::Up, &c);
        n.handle(Action::Up, &c);
        assert_eq!(n.all_apps, 1);
        assert!(
            n.handle(Action::Up, &c).is_empty(),
            "nothing above the top row"
        );
    }

    #[test]
    fn quick_settings_layout() {
        let c = Counts {
            notifications: 0,
            ..counts()
        };
        let mut n = booted();
        n.handle(Action::Menu, &c);
        assert!(n.quick_open);
        n.handle(Action::Right, &c);
        assert_eq!(n.quick, QS_AUDIO);
        n.handle(Action::Down, &c);
        assert_eq!(
            n.quick, QS_SETTINGS,
            "Settings sits under Audio output, on the right"
        );
        assert!(n.handle(Action::Right, &c).is_empty());
        n.handle(Action::Left, &c);
        assert_eq!(n.quick, QS_SLEEP);
        n.handle(Action::Left, &c);
        n.handle(Action::Left, &c);
        assert_eq!(n.quick, QS_POWER_OFF);
        n.handle(Action::Up, &c);
        assert_eq!(n.quick, QS_NETWORK);
        n.handle(Action::Down, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Restart]);
        n.quick = QS_SLEEP;
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Sleep]);
        assert!(!n.quick_open);
    }

    #[test]
    fn quick_notifications_sit_between_tiles_and_buttons() {
        let c = counts(); // 3 notifications
        let mut n = booted();
        n.handle(Action::Menu, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_notif, Some(0), "Clear all first");
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_notif, Some(3));
        n.handle(Action::Down, &c);
        assert_eq!((n.quick_notif, n.quick), (None, QS_POWER_OFF));
        n.handle(Action::Up, &c);
        assert_eq!(n.quick_notif, Some(3), "back up into the last one");
        n.quick_notif = Some(0);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ClearNotifications]);
        assert_eq!((n.quick_notif, n.quick), (None, QS_NETWORK));
        // Without notifications, Down goes straight to the buttons.
        let empty = Counts {
            notifications: 0,
            ..counts()
        };
        n.handle(Action::Down, &empty);
        assert_eq!((n.quick_notif, n.quick), (None, QS_POWER_OFF));
    }

    #[test]
    fn quick_audio_list_skips_unavailable_and_closes_on_choice() {
        let c = counts(); // options: ok, ok, unavailable, ok
        let mut n = booted();
        n.handle(Action::Menu, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::QuickAudioOpen]);
        n.open_quick_audio(1);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_audio, Some(3));
        assert!(n.handle(Action::Down, &c).is_empty());
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::QuickAudioChoose(3)]);
        assert_eq!(n.quick_audio, None);
        assert!(n.quick_open, "back to the tiles");
        n.open_quick_audio(0);
        n.handle(Action::Back, &c);
        assert!(n.quick_audio.is_none() && n.quick_open);
    }

    #[test]
    fn player_keys() {
        let c = counts();
        let mut n = booted();
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchHome(0)]);
        n.open_player();
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::Seek(30_000)]);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::StopPlayback]);
        n.leave_player();
        assert_eq!(n.screen, Screen::Home);
        // Play plays and Pause pauses; only Play/Pause (and OK) toggle.
        n.open_player();
        assert_eq!(n.handle(Action::Play, &c), vec![Effect::Play]);
        assert_eq!(n.handle(Action::Pause, &c), vec![Effect::Pause]);
        assert_eq!(n.handle(Action::PlayPause, &c), vec![Effect::PlayPause]);
        n.open_player_panel(PlayerButton::Audio, 0);
        assert_eq!(n.handle(Action::Pause, &c), vec![Effect::Pause]);
        assert_eq!(n.handle(Action::Play, &c), vec![Effect::Play]);
    }

    #[test]
    fn seeking_moves_the_playhead_then_ok_seeks_and_back_stays() {
        let mut n = booted();
        n.open_player();
        let mut c = counts();
        assert_eq!(n.handle(Action::Left, &c), vec![Effect::Seek(-10_000)]);
        assert_eq!(n.handle(Action::Rewind, &c), vec![Effect::Seek(-10_000)]);
        c.scrubbing = true;
        assert_eq!(
            n.handle(Action::FastForward, &c),
            vec![Effect::Seek(30_000)]
        );
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ScrubCommit]);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::ScrubCancel]);
        assert_eq!(n.screen, Screen::Player, "Back while seeking doesn't stop");
        // Stop still stops; play and pause still work.
        assert_eq!(n.handle(Action::PlayPause, &c), vec![Effect::PlayPause]);
        assert_eq!(n.handle(Action::Stop, &c), vec![Effect::StopPlayback]);
    }

    #[test]
    fn live_tv_zaps_and_lists_its_channels() {
        let mut n = Nav::new();
        let c = Counts {
            live: Some((5, 2)),
            ..counts()
        };
        n.splash_done();
        n.open_player();
        assert_eq!(n.handle(Action::ChannelUp, &c), vec![Effect::Zap(1)]);
        assert_eq!(n.handle(Action::ChannelDown, &c), vec![Effect::Zap(-1)]);
        assert_eq!(
            n.handle(Action::Down, &c),
            vec![Effect::PlayerControls],
            "Down doesn't zap"
        );
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::PlayerControls]);
        assert_eq!(
            n.handle(Action::PlayPause, &c),
            vec![Effect::PlayerControls],
            "a channel that can't be paused"
        );
        // OK: the list, on the channel that is on.
        n.handle(Action::Ok, &c);
        assert_eq!(n.live_guide, Some(2));
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.handle(Action::Down, &c), vec![], "the last one");
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Tune(4)]);
        assert_eq!(n.live_guide, None);
        n.handle(Action::Guide, &c);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::Moved]);
        assert_eq!(n.live_guide, None);
        assert_eq!(n.screen, Screen::Player, "Back closes the list only");
        // Up: the buttons, where the channel keys still zap.
        assert_eq!(
            n.handle(Action::Up, &c),
            vec![Effect::PlayerControls],
            "Up doesn't zap"
        );
        assert!(n.player_button.is_some());
        assert_eq!(n.handle(Action::ChannelUp, &c), vec![Effect::Zap(1)]);
        assert_eq!(n.handle(Action::Down, &c), vec![Effect::Moved]);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::StopPlayback]);
    }

    #[test]
    fn live_tv_that_can_be_paused_pauses_and_moves_in_what_is_kept() {
        let mut n = booted();
        n.open_player();
        // At live: the play keys and Left and Right are the player's, OK
        // still lists the channels.
        let mut c = Counts {
            live: Some((5, 2)),
            live_shift: Some(false),
            ..counts()
        };
        assert_eq!(n.handle(Action::PlayPause, &c), vec![Effect::PlayPause]);
        assert_eq!(n.handle(Action::Pause, &c), vec![Effect::Pause]);
        assert_eq!(n.handle(Action::Left, &c), vec![Effect::Seek(-10_000)]);
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::Seek(30_000)]);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Moved]);
        assert_eq!(n.live_guide, Some(2));
        n.handle(Action::Back, &c);
        // Moving: OK seeks there, Back leaves it.
        c.scrubbing = true;
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ScrubCommit]);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::ScrubCancel]);
        // Paused or behind live: OK plays or pauses.
        c.scrubbing = false;
        c.live_shift = Some(true);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::PlayPause]);
        assert_eq!(n.live_guide, None);
        assert_eq!(n.handle(Action::ChannelUp, &c), vec![Effect::Zap(1)]);
        // Go to live, first of the buttons: OK on it.
        c.player_buttons.insert(0, PlayerButton::Live);
        n.handle(Action::Up, &c);
        assert_eq!(n.player_button, Some(PlayerButton::Live));
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::PlayerPanel(PlayerButton::Live)]
        );
        // From a panel, Left onto it: no panel opens.
        n.player_button = Some(PlayerButton::About);
        n.open_player_panel(PlayerButton::About, 0);
        assert_eq!(n.handle(Action::Left, &c), vec![Effect::Moved]);
        assert_eq!(n.player_button, Some(PlayerButton::Live));
        assert!(!n.player_panel);
    }

    #[test]
    fn player_buttons_and_panels() {
        let c = counts();
        let mut n = booted();
        n.open_player();
        // Up from the progress bar: the first button.
        assert_eq!(n.handle(Action::Up, &c), vec![Effect::PlayerControls]);
        assert_eq!(n.player_button, Some(PlayerButton::About));
        assert!(n.handle(Action::Left, &c).is_empty(), "first button");
        n.handle(Action::Right, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.player_button, Some(PlayerButton::Audio));
        // OK opens its panel (the shell focuses the track in use).
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::PlayerPanel(PlayerButton::Audio)]
        );
        n.open_player_panel(PlayerButton::Audio, 1);
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert!(n.handle(Action::Down, &c).is_empty(), "last row");
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::PlayerPick(PlayerButton::Audio, 3)]
        );
        assert!(n.player_panel, "stays open on a pick");
        // Left and Right: the next button's panel.
        assert_eq!(
            n.handle(Action::Right, &c),
            vec![Effect::PlayerPanel(PlayerButton::Chapters)]
        );
        // Back closes the panel, then hides the controls; then stops.
        n.handle(Action::Back, &c);
        assert!(!n.player_panel);
        assert_eq!(n.player_button, Some(PlayerButton::Audio));
        let mut c = c;
        c.player_controls = true;
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::HideControls]);
        assert_eq!(n.player_button, None);
        c.player_controls = false;
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::StopPlayback]);
    }

    #[test]
    fn back_hides_the_player_controls_before_it_stops() {
        let mut c = counts();
        c.player_controls = true;
        let mut n = booted();
        n.open_player();
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::HideControls]);
        assert_eq!(n.screen, Screen::Player);
        // Moving the playhead: Back leaves that first.
        c.scrubbing = true;
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::ScrubCancel]);
        c.scrubbing = false;
        // Stop stops, controls or not.
        assert_eq!(n.handle(Action::Stop, &c), vec![Effect::StopPlayback]);
        // From the buttons, Down only goes to the progress bar.
        n.handle(Action::Up, &c);
        assert_eq!(n.handle(Action::Down, &c), vec![Effect::Moved]);
        assert_eq!(n.player_button, None);
    }

    #[test]
    fn player_remote_keys_open_their_panels() {
        let c = counts();
        let mut n = booted();
        n.open_player();
        assert_eq!(
            n.handle(Action::Info, &c),
            vec![Effect::PlayerPanel(PlayerButton::Info)]
        );
        n.open_player_panel(PlayerButton::Info, 0);
        // Info scrolls, never picks; the Info key closes it.
        n.handle(Action::Down, &c);
        assert_eq!(n.player_row, 1);
        assert!(n.handle(Action::Ok, &c).is_empty());
        n.handle(Action::Info, &c);
        assert!(!n.player_panel);
        assert_eq!(
            n.handle(Action::Tracks, &c),
            vec![Effect::PlayerPanel(PlayerButton::Subtitles)]
        );
    }

    #[test]
    fn player_buttons_the_title_lacks_are_skipped_and_dropped() {
        let mut c = counts();
        c.player_buttons = vec![
            PlayerButton::Subtitles,
            PlayerButton::Audio,
            PlayerButton::Info,
        ];
        let mut n = booted();
        n.open_player();
        n.handle(Action::Up, &c);
        assert_eq!(n.player_button, Some(PlayerButton::Subtitles), "no About");
        n.handle(Action::Right, &c);
        n.handle(Action::Right, &c);
        assert_eq!(
            n.player_button,
            Some(PlayerButton::Info),
            "no Chapters between"
        );
        // Focus on a button that goes: back to the progress bar.
        n.open_player_panel(PlayerButton::Chapters, 2);
        n.clamp(&c);
        assert_eq!((n.player_button, n.player_panel), (None, false));
    }

    #[test]
    fn home_from_the_player_stops_playback() {
        let c = counts();
        let mut n = booted();
        n.open_player();
        assert_eq!(
            n.handle(Action::Home, &c),
            vec![Effect::StopPlayback, Effect::WentHome]
        );
        assert_eq!(n.screen, Screen::Home);
        // Elsewhere, Home only goes home.
        n.open_app();
        assert_eq!(n.handle(Action::Home, &c), vec![Effect::WentHome]);
    }

    #[test]
    fn power_key_leaves_the_choice_to_the_setting() {
        let c = counts();
        let mut n = booted();
        n.open_app();
        assert_eq!(n.handle(Action::Power, &c), vec![Effect::PowerButton]);
        assert!(
            n.dialog.is_none(),
            "the shell opens the menu only if set to"
        );
    }

    #[test]
    fn holding_home_opens_quick_settings_over_anything() {
        let mut n = booted();
        n.open_player();
        assert_eq!(n.home_held(), vec![Effect::Moved]);
        assert!(n.quick_open);
        assert_eq!(n.screen, Screen::Player, "the player stays under the panel");
        let mut n = booted();
        n.open_app();
        n.open_power_dialog();
        n.home_held();
        assert!(n.quick_open && n.dialog.is_none());
        let mut n = booted();
        n.home_moving = true;
        assert_eq!(n.home_held(), vec![Effect::MoveDone(false)]);
        assert!(!n.home_moving);
        let mut n = Nav::default();
        assert_eq!(n.screen, Screen::Splash);
        assert_eq!(n.home_held(), vec![]);
        assert!(!n.quick_open);
    }

    #[test]
    fn home_key_resets_everything() {
        let c = counts();
        let mut n = booted();
        n.open_app();
        n.open_power_dialog();
        n.handle(Action::Home, &c);
        assert_eq!(n.screen, Screen::Home);
        assert!(n.dialog.is_none() && !n.quick_open);
    }

    #[test]
    fn menu_opens_quick_settings_everywhere_but_player() {
        let c = counts();
        let mut n = booted();
        n.open_app();
        n.handle(Action::Menu, &c);
        assert!(n.quick_open, "the app never gets Menu");
        n.handle(Action::Back, &c);
        n.open_player();
        // In the player, Menu goes to its buttons.
        assert_eq!(n.handle(Action::Menu, &c), vec![Effect::PlayerControls]);
        assert!(!n.quick_open);
        assert_eq!(n.player_button, Some(PlayerButton::About));
    }

    #[test]
    fn home_key_lands_on_apps_row() {
        let c = counts();
        let mut n = booted();
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Top);
        n.handle(Action::Home, &c);
        assert_eq!(n.home_zone, HomeZone::Apps);
    }

    #[test]
    fn confirm_refresh_rate_dialog() {
        let c = counts();
        let mut n = booted();
        n.dialog = Some(Dialog {
            kind: DialogKind::ConfirmMode,
            focus: CONFIRM_REVERT,
        });
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::ConfirmMode(false)],
            "OK on the default goes back"
        );
        n.dialog = Some(Dialog {
            kind: DialogKind::ConfirmMode,
            focus: CONFIRM_REVERT,
        });
        n.handle(Action::Up, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ConfirmMode(true)]);
        n.dialog = Some(Dialog {
            kind: DialogKind::ConfirmMode,
            focus: CONFIRM_KEEP,
        });
        assert_eq!(
            n.handle(Action::Back, &c),
            vec![Effect::ConfirmMode(false)],
            "Back never keeps"
        );
    }

    #[test]
    fn keyboard_screen() {
        let c = counts();
        let mut n = booted();
        n.open_app();
        n.open_keyboard();
        assert_eq!(n.screen, Screen::Keyboard);
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::KeyPress(1, 0)],
            "starts on 'q'"
        );
        n.handle(Action::Right, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.keyboard_focus, (2, 1), "'w' down is 's'");
        // Back: from the symbols to the letters, then out.
        let mut c = c;
        c.keyboard_symbols = true;
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::KeyboardLetters]);
        assert_eq!(n.screen, Screen::Keyboard);
        c.keyboard_symbols = false;
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::KeyboardCancel]);
        assert_eq!(n.screen, Screen::App, "back to the app that asked");
    }

    #[test]
    fn apps_get_their_actions_and_stack() {
        let c = counts();
        let mut n = booted();
        n.open_app();
        assert_eq!(
            n.handle(Action::Back, &c),
            vec![Effect::AppAction(Action::Back)],
            "Back is the app's to decide"
        );
        assert_eq!(
            n.handle(Action::Info, &c),
            vec![Effect::AppAction(Action::Info)]
        );
        assert_eq!(
            n.handle(Action::VolumeUp, &c),
            vec![Effect::Volume(1)],
            "volume stays the system's"
        );
        // An app opens another (a link); the player plays over the second.
        n.open_app();
        n.open_player();
        assert_eq!(n.apps_open(), 2);
        n.leave_player();
        assert_eq!(n.screen, Screen::App);
        n.close_app();
        assert_eq!((n.screen, n.apps_open()), (Screen::App, 1));
        n.close_app();
        assert_eq!((n.screen, n.apps_open()), (Screen::Home, 0));
        // Back to the first of three apps: those over it are dropped.
        n.open_app();
        n.open_app();
        n.open_keyboard();
        n.back_to_app(0);
        assert_eq!((n.screen, n.apps_open()), (Screen::App, 1));
        n.close_app();
        assert_eq!(n.screen, Screen::Home);
    }

    #[test]
    fn home_rows_under_the_apps() {
        let c = counts(); // rows of 3 and 1 cards
        let mut n = booted();
        n.handle(Action::Down, &c);
        assert_eq!((n.home_zone, n.home_card), (HomeZone::Rows, (0, 0)));
        n.handle(Action::Right, &c);
        n.handle(Action::Right, &c);
        assert!(n.handle(Action::Right, &c).is_empty(), "end of the row");
        n.handle(Action::Down, &c);
        assert_eq!(n.home_card, (1, 0), "the next row holds one card");
        assert!(n.handle(Action::Down, &c).is_empty());
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::OpenCard { row: 1, card: 0 }]
        );
        n.handle(Action::Up, &c);
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Apps);
        // The rows go away (their app unpublished them): focus to the apps.
        n.home_zone = HomeZone::Rows;
        n.clamp(&Counts {
            home_rows: vec![],
            featured: 0,
            ..counts()
        });
        assert_eq!(n.home_zone, HomeZone::Apps);
        let none = Counts {
            home_rows: vec![],
            featured: 0,
            ..counts()
        };
        n.handle(Action::Down, &none);
        assert_eq!(
            n.home_zone,
            HomeZone::Apps,
            "no rows: nothing below the apps"
        );
    }

    #[test]
    fn app_options_and_moving_on_home() {
        let c = counts(); // 7 apps and All apps on Home
        let mut n = booted();
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchHome(0)]);
        // OK held on the first tile (the shell opens the options).
        n.dialog = Some(Dialog {
            kind: DialogKind::AppOptions {
                from_home: true,
                on_home: true,
            },
            focus: 0,
        });
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert!(n.handle(Action::Down, &c).is_empty(), "three options");
        n.dialog = Some(Dialog {
            kind: DialogKind::AppOptions {
                from_home: true,
                on_home: true,
            },
            focus: 0,
        });
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::AppOption(AppChoice::Move)]
        );
        assert!(n.home_moving);
        assert!(n.handle(Action::Left, &c).is_empty(), "already first");
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::MoveApp(1)]);
        assert_eq!(n.home_app, 1, "focus moves with it");
        assert!(
            n.handle(Action::Up, &c).is_empty(),
            "nothing else while moving"
        );
        assert!(
            !n.quick_open && n.handle(Action::Menu, &c).is_empty(),
            "not even Quick settings"
        );
        n.home_app = 6;
        assert!(
            n.handle(Action::Right, &c).is_empty(),
            "never past All apps"
        );
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::MoveDone(false)]);
        assert!(!n.home_moving);
        // Remove from Home, from the options.
        n.dialog = Some(Dialog {
            kind: DialogKind::AppOptions {
                from_home: true,
                on_home: true,
            },
            focus: 1,
        });
        assert_eq!(
            n.handle(Action::Ok, &c),
            vec![Effect::AppOption(AppChoice::ToggleHome)]
        );
        // In All apps: Add or Remove, then Cancel.
        n.open_all_apps();
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchApp(0)]);
        n.dialog = Some(Dialog {
            kind: DialogKind::AppOptions {
                from_home: false,
                on_home: false,
            },
            focus: 1,
        });
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Moved], "Cancel");
        // Home while moving: moving ends.
        n.go_home();
        n.home_moving = true;
        n.handle(Action::Home, &c);
        assert!(!n.home_moving);
    }
}
