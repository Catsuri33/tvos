//! Shell state: owns navigation, settings and service state, applies effects
//! and pushes everything into the Slint window.

use crate::data::{self, Builtin};
use crate::files;
use crate::keyboard::{self, Key, Page};
use crate::nav::*;
use crate::services::{Services, Update};
use crate::{AppEntry, AppWindow, ChoiceRow, InfoRow, DialogOption, NotificationRow, KeyCap, NavEntry, QuickTileData, SettingRow};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tvos_display::Mode;
use tvos_ipc::*;
use tvos_policy::{DisplayPolicy, StoragePolicy};
use tvos_settings::{FrameRateMatching, HdrMode, Store, SurroundMode};

/// What the platform backend lets the shell do with the display.
pub trait Host {
    /// Current output, if this backend owns a real display.
    fn display(&self) -> Option<DisplayState>;
    /// Blank (sleep / screen saver) or unblank the output.
    fn set_blank(&self, blank: bool);
    /// Switch to a playback mode, or back to the UI mode with `None`.
    fn switch_mode(&self, mode: Option<Mode>) -> Result<(), String>;
    /// Make `mode` the UI mode (the user's resolution and refresh rate) and
    /// switch to it.
    fn set_ui_mode(&self, mode: Mode) -> Result<(), String>;
    /// Variable refresh rate on or off (seamless frame rate matching).
    fn set_vrr(&self, on: bool) -> Result<(), String>;
    /// Show the player's video frames (the ring at `path`) under the UI, or
    /// stop (None). Backends without a display of their own ignore it.
    fn video(&self, _path: Option<&str>) {}
    /// How the video's frames reached the screen so far.
    fn video_totals(&self) -> Option<crate::platform::video::FrameTotals> {
        None
    }
}

#[derive(Debug, Clone)]
pub struct DisplayState {
    pub connector: String,
    pub tv_name: Option<String>,
    pub mode: Mode,
    pub ui_mode: Mode,
    /// What the policy picks on its own ("Auto").
    pub auto_mode: Mode,
    pub offered: Vec<Mode>,
    /// The TV's native resolution (the mode its EDID marks preferred).
    pub native: Option<(u32, u32)>,
    pub hdr_pq: bool,
    pub hdr_hlg: bool,
    /// VRR range the TV declares in its EDID, (min, max) Hz.
    pub tv_vrr: Option<(f64, f64)>,
    /// Whether the GPU driver can drive this output with VRR. Seamless
    /// matching needs both.
    pub vrr_capable: bool,
    /// Everything the TV's EDID says, for Settings > Diagnostics.
    pub edid: Option<tvos_display::edid::Edid>,
    /// The GPU's kernel driver.
    pub driver: String,
    /// The connector's `max bpc` value and the most the driver allows.
    pub max_bpc: Option<(u64, u64)>,
    /// The driver can send HDR metadata to the TV.
    pub hdr_metadata: bool,
}

impl DisplayState {
    /// VRR range usable right now: declared by the TV and supported by the driver.
    pub fn vrr(&self) -> Option<(f64, f64)> {
        self.tv_vrr.filter(|_| self.vrr_capable)
    }
}

/// Backend without a display of its own (desktop window, headless).
pub struct NoHost;
impl Host for NoHost {
    fn display(&self) -> Option<DisplayState> {
        None
    }
    fn set_blank(&self, _: bool) {}
    fn switch_mode(&self, mode: Option<Mode>) -> Result<(), String> {
        if let Some(m) = mode {
            log::info!("display: would switch to {} (no display owned in this backend)", m.label());
        }
        Ok(())
    }
    fn set_ui_mode(&self, _: Mode) -> Result<(), String> {
        Err("no display owned in this backend".into())
    }
    fn set_vrr(&self, _: bool) -> Result<(), String> {
        Err("no display owned in this backend".into())
    }
}

/// How many notifications the history keeps.
const NOTIFICATIONS_KEPT: usize = 50;

/// A toast, kept in the history.
#[derive(Debug, Clone)]
struct Notification {
    text: String,
    /// 0 success, 1 info, 2 warning.
    tone: i32,
    /// Unix time it was shown.
    at: i64,
    read: bool,
}

/// "14:05" today, "29 Nov 14:05" before.
fn notification_time(at: i64, now: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let local = |t: i64| {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&(t as libc::time_t), &mut tm) };
        tm
    };
    let (t, today) = (local(at), local(now));
    let hm = format!("{:02}:{:02}", t.tm_hour, t.tm_min);
    if (t.tm_year, t.tm_yday) == (today.tm_year, today.tm_yday) {
        hm
    } else {
        format!("{} {} {hm}", t.tm_mday, MONTHS[t.tm_mon as usize % 12])
    }
}

/// Settings with several values, each shown on the Choice screen.
#[derive(Debug, Clone, PartialEq)]
enum ChoiceKind {
    Hdr,
    FrameRate,
    /// The open audio device's settings.
    Surround,
    AudioDelay,
    /// Which device sound goes to.
    AudioOutput,
    ScreenSaver,
    Resolution,
    RefreshRate,
    /// What to do with a saved or connected Wi-Fi network.
    Wifi(String),
    /// What to do with a paired Bluetooth device (its address).
    Bt(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ChoiceValue {
    Hdr(HdrMode),
    FrameRate(FrameRateMatching),
    Surround(SurroundMode),
    AudioDelay(i32),
    /// None = Auto; else an index in `audio_device_list()`.
    AudioOutput(Option<usize>),
    ScreenSaver(u32),
    /// The UI mode: the settings to save (None = Auto) and the TV's mode
    /// they give.
    UiMode { size: Option<(u32, u32)>, hz: Option<f64>, mode: Mode },
    WifiConnect,
    WifiDisconnect,
    WifiForget,
    BtConnect,
    BtDisconnect,
    BtForget,
}

#[derive(Debug, Clone)]
struct ChoiceOption {
    label: String,
    description: String,
    /// Why it can't be chosen here; shown instead of the description.
    unavailable: Option<String>,
    value: ChoiceValue,
}

struct ChoicePage {
    title: String,
    intro: String,
    options: Vec<ChoiceOption>,
    /// The option in effect (unavailable saved values show as their fallback).
    current: usize,
}

/// Choice screen geometry, matching ui/choice.slint.
const CHOICE_VIEWPORT: f32 = 1080.0 - 184.0;
fn choice_row_height(o: &ChoiceOption) -> f32 {
    if o.description.is_empty() && o.unavailable.is_none() { 72.0 } else { 96.0 }
}

/// The keyboard screen's text field (a Wi-Fi password for `ssid`).
#[derive(Debug, Default)]
struct KeyboardView {
    ssid: String,
    text: String,
    symbols: bool,
    shift: bool,
    reveal: bool,
    error: Option<String>,
}

impl KeyboardView {
    fn page(&self) -> Page {
        if self.symbols { Page::Symbols } else { Page::Letters }
    }
}

/// Signal strength in words, from dBm.
fn bt_kind_label(k: BtDeviceKind) -> &'static str {
    match k {
        BtDeviceKind::Controller => "Game controller",
        BtDeviceKind::Headphones => "Headphones",
        BtDeviceKind::Speaker => "Speaker",
        BtDeviceKind::Keyboard => "Keyboard",
        BtDeviceKind::Mouse => "Mouse",
        BtDeviceKind::Remote => "Remote",
        BtDeviceKind::Phone => "Phone",
        BtDeviceKind::Computer => "Computer",
        BtDeviceKind::Other => "Bluetooth device",
    }
}

/// "Game controller · Connected · battery 80%".
fn bt_device_summary(d: &BtDevice) -> String {
    let mut parts = vec![bt_kind_label(d.kind).to_string(), if d.connected { "Connected" } else { "Paired" }.to_string()];
    if let Some(b) = d.battery {
        parts.push(format!("battery {b}%"));
    }
    parts.join(" · ")
}

fn signal_label(dbm: i16) -> &'static str {
    match dbm {
        -55.. => "Excellent signal",
        -67..=-56 => "Good signal",
        -75..=-68 => "Fair signal",
        _ => "Weak signal",
    }
}

/// A resolution or refresh-rate change waiting for "Keep".
#[derive(Debug, Clone)]
struct ModeConfirm {
    previous: Mode,
    new_mode: Mode,
    /// Settings to save if kept (None = Auto): resolution, refresh rate.
    new_size: Option<(u32, u32)>,
    new_hz: Option<f64>,
    deadline: Instant,
}

/// How long "Keep this refresh rate?" waits before going back.
const MODE_CONFIRM_SECS: u64 = 15;

const CATEGORIES: [(&str, &str); CAT_COUNT] = [
    ("Network & internet", "wifi"),
    ("Display", "monitor"),
    ("Sound", "volume"),
    ("Bluetooth & accessories", "bluetooth"),
    ("Privacy", "shield"),
    ("Accessibility", "accessibility"),
    ("System", "info"),
    ("Diagnostics", "activity"),
];

const SCREEN_SAVER_STEPS: [u32; 5] = [0, 5, 10, 30, 60];

/// What OK on a settings row does.
#[derive(Debug, Clone, PartialEq)]
enum RowId {
    Info,
    Hdr,
    FrameRate,
    ScreenSaver,
    ReduceMotion,
    TakeOverInput,
    Resolution,
    RefreshRate,
    AudioOutput,
    /// Opens this device's settings page.
    AudioDevice(String),
    DeviceSurround,
    DevicePassthrough(String),
    DeviceDelay,
    DeviceForget,
    WifiNetwork(String),
    WifiScan,
    /// A paired Bluetooth device (its address): opens its choices.
    BtDevice(String),
    /// A device found by the scan: pairs it.
    BtPair(String),
    BtScan,
    RestartService(String),
    Restart,
    Poweroff,
}

/// Files list geometry, matching ui/files.slint: rows are 88px tall with
/// 8px between them, in a viewport below the folder header.
const FILES_PITCH: f32 = 96.0;
const FILES_VIEWPORT: f32 = 1080.0 - 54.0 - 34.0 - 150.0;
/// Rows given to the UI beyond what fits, so scrolling never shows a gap.
const FILES_SPARE_ROWS: usize = 3;

#[derive(Debug, Default)]
struct FilesView {
    volumes: Vec<Volume>,
    /// The first volume list from devd has arrived (no toasts for drives
    /// that were already plugged in at boot).
    seen: bool,
    /// Volume whose folder is loaded, path below its root, and entries.
    volume_id: Option<String>,
    path: Vec<String>,
    entries: Vec<files::Entry>,
    error: Option<String>,
    /// Folder load in flight: generation and start time.
    loading: Option<(u64, Instant)>,
    generation: u64,
    /// Entry to focus once the folder has loaded (the folder we came out of).
    restore: Option<String>,
    scroll: f32,
}

/// What the player screen says about what plays.
#[derive(Debug, Clone)]
struct NowPlaying {
    title: String,
    subtitle: String,
}

#[derive(Debug, Default)]
struct PlayerView {
    now: Option<NowPlaying>,
    /// Video frames are on screen (the player sent its frame ring).
    video: bool,
    /// The player's latest report, for the information panel.
    stats: Option<PlaybackStats>,
    /// What the display did for this video, in words.
    display_note: String,
    info: Option<MediaInfo>,
    state: Option<PlaybackState>,
    position_ms: u64,
    controls_until: Option<Instant>,
    connected: bool,
}

pub struct Shell {
    ui: slint::Weak<AppWindow>,
    pub nav: Nav,
    store: Store,
    services: Services,
    host: Rc<dyn Host>,
    display_policy: Option<DisplayPolicy>,

    net: Option<NetStatus>,
    audio: Option<AudioStatus>,
    /// Audio device whose settings page is open (Settings > Sound > device).
    audio_page: Option<String>,
    init_services: Option<Vec<ServiceStatus>>,
    cec: Option<CecStatus>,

    player: PlayerView,
    revert_mode_at: Option<Instant>,
    mode_switched: bool,
    /// VRR is on for the current video (seamless matching).
    vrr_on: bool,
    mode_confirm: Option<ModeConfirm>,
    /// Setting shown on the Choice screen.
    choice: Option<ChoiceKind>,
    /// The keyboard screen's text field.
    keyboard: KeyboardView,
    /// Last Wi-Fi failure already shown (netd's WifiError::seq).
    wifi_error_seq: u32,
    /// btd's view; `None` while btd isn't reachable.
    bt: Option<BtStatus>,
    bt_error_seq: u32,
    /// When the shell last asked btd to scan (while the Bluetooth page is
    /// open; renewed every minute, stopped when it closes).
    bt_scan: Option<Instant>,

    toast: Option<(String, i32, Instant)>,
    /// Everything shown as a toast, newest first (this boot only).
    notifications: std::collections::VecDeque<Notification>,
    asleep: bool,
    last_input: Instant,
    started: Instant,

    files: FilesView,
    /// Load folders on the UI thread (headless renders need determinism).
    pub files_sync: bool,
    supported_formats: String,

    rows: Vec<RowId>,
    m_home_apps: Rc<VecModel<AppEntry>>,
    m_all_apps: Rc<VecModel<AppEntry>>,
    m_quick: Rc<VecModel<QuickTileData>>,
    m_quick_audio: Rc<VecModel<ChoiceRow>>,
    m_notifications: Rc<VecModel<NotificationRow>>,
    m_rows: Rc<VecModel<SettingRow>>,
    m_drives: Rc<VecModel<NavEntry>>,
    m_files: Rc<VecModel<SettingRow>>,
    m_dialog: Rc<VecModel<DialogOption>>,
    m_choice: Rc<VecModel<ChoiceRow>>,
    m_keys: Rc<VecModel<KeyCap>>,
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

fn icon(name: &str, ui: &AppWindow) -> SharedString {
    let i = ui.global::<crate::Icons>();
    match name {
        "wifi" => i.get_wifi(),
        "monitor" => i.get_monitor(),
        "remote" => i.get_remote(),
        "shield" => i.get_shield(),
        "accessibility" => i.get_accessibility(),
        "info" => i.get_info(),
        "activity" => i.get_activity(),
        "bluetooth" => i.get_bluetooth(),
        "gamepad" => i.get_gamepad(),
        "headphones" => i.get_headphones(),
        "keyboard" => i.get_keyboard(),
        "ethernet" => i.get_ethernet(),
        "volume" => i.get_volume(),
        "input" => i.get_input(),
        "moon" => i.get_moon(),
        "tv" => i.get_tv(),
        "power" => i.get_power(),
        "alert" => i.get_alert(),
        "gear" => i.get_gear(),
        "folder" => i.get_folder(),
        "search" => i.get_search(),
        _ => SharedString::new(),
    }
}

fn app_icon(i: data::Icon) -> &'static str {
    match i {
        data::Icon::Folder => "folder",
        data::Icon::Gear => "gear",
    }
}

fn surround_description(m: SurroundMode) -> &'static str {
    match m {
        SurroundMode::Auto => "Passes through the formats this device decodes and that are on below, decodes the rest.",
        SurroundMode::Pcm => "Decodes everything here and sends multichannel PCM. Never a bitstream.",
        SurroundMode::Stereo => "Decodes everything to two channels.",
    }
}

fn delay_label(ms: i32) -> String {
    match ms {
        0 => "0 ms".into(),
        ms if ms > 0 => format!("+{ms} ms"),
        ms => format!("−{} ms", -ms),
    }
}

fn kind_label(k: OutputKind) -> &'static str {
    match k {
        OutputKind::Hdmi => "HDMI",
        OutputKind::Usb => "USB",
        OutputKind::Analog => "Headphone jack / speakers",
        OutputKind::Bluetooth => "Bluetooth",
    }
}

/// A passthrough format's full name.
fn format_name(f: &str) -> &str {
    match f {
        "ac3" => "Dolby Digital (AC-3)",
        "eac3" => "Dolby Digital Plus (E-AC-3)",
        "truehd" => "Dolby TrueHD",
        "dts" => "DTS",
        "dtshd-ma" => "DTS-HD Master Audio",
        other => other,
    }
}

fn format_short(f: &str) -> String {
    match f {
        "dtshd-ma" => "DTS-HD MA".into(),
        "truehd" => "TrueHD".into(),
        other => other.to_uppercase(),
    }
}

/// One line of the player's information panel.
#[derive(Debug, Clone, PartialEq)]
pub struct InfoLine {
    pub header: &'static str,
    pub label: &'static str,
    pub value: String,
    /// Something isn't as good as it could be (late frames, HDR shown as SDR...).
    pub warn: bool,
}

/// A codec's usual name.
fn codec_name(c: &str) -> String {
    match c {
        "hevc" => "HEVC".into(),
        "h264" => "H.264".into(),
        "av1" => "AV1".into(),
        "vp9" => "VP9".into(),
        "vp8" => "VP8".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg4" => "MPEG-4".into(),
        "vc1" => "VC-1".into(),
        "wrapped_avframe" | "rawvideo" => "Raw video".into(),
        "aac" => "AAC".into(),
        "ac3" => "AC-3".into(),
        "eac3" => "E-AC-3".into(),
        "truehd" | "mlp" => "TrueHD".into(),
        "dts" => "DTS".into(),
        "flac" => "FLAC".into(),
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "mp3" => "MP3".into(),
        c if c.starts_with("pcm_") => "PCM".into(),
        other => other.to_uppercase(),
    }
}

/// The passthrough format name audiod uses for a codec, if it has one.
fn passthrough_format(codec: &str, profile: &str) -> Option<&'static str> {
    match codec {
        "ac3" => Some("ac3"),
        "eac3" => Some("eac3"),
        "truehd" | "mlp" => Some("truehd"),
        "dts" if profile.contains("MA") || profile.contains("HRA") => Some("dtshd-ma"),
        "dts" => Some("dts"),
        _ => None,
    }
}

fn rate_text(r: u32) -> String {
    if r % 1000 == 0 { format!("{} kHz", r / 1000) } else { format!("{:.1} kHz", r as f64 / 1000.0) }
}

fn kbps_text(k: u32) -> String {
    if k >= 1000 { format!("{:.1} Mb/s", k as f64 / 1000.0) } else { format!("{k} kb/s") }
}

/// A mode change in words: the rate alone when only it changes ("50 Hz"),
/// else the whole mode ("2160p 60 Hz").
fn mode_change_label(from: Mode, to: Mode) -> String {
    if from.size() == to.size() { to.rate_label() } else { to.label() }
}

fn row(label: &str, value: impl Into<String>) -> SettingRow {
    SettingRow { label: label.into(), value: value.into().into(), ..Default::default() }
}

impl Shell {
    pub fn new(ui: &AppWindow, services: Services, host: Rc<dyn Host>, store: Store) -> Self {
        let display_policy = match DisplayPolicy::load() {
            Ok(p) => Some(p),
            Err(e) => {
                log::error!("{e}");
                None
            }
        };
        let s = Self {
            ui: ui.as_weak(),
            nav: Nav::new(),
            store,
            services,
            host,
            display_policy,
            net: None,
            audio: None,
            audio_page: None,
            init_services: None,
            cec: None,
            player: PlayerView::default(),
            revert_mode_at: None,
            mode_switched: false,
            vrr_on: false,
            mode_confirm: None,
            choice: None,
            keyboard: KeyboardView::default(),
            wifi_error_seq: 0,
            bt: None,
            bt_error_seq: 0,
            bt_scan: None,
            toast: None,
            notifications: Default::default(),
            asleep: false,
            last_input: Instant::now(),
            started: Instant::now(),
            files: FilesView::default(),
            files_sync: false,
            supported_formats: StoragePolicy::load()
                .map(|p| p.filesystem.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
            rows: Vec::new(),
            m_home_apps: Rc::new(VecModel::default()),
            m_all_apps: Rc::new(VecModel::default()),
            m_quick: Rc::new(VecModel::default()),
            m_quick_audio: Rc::new(VecModel::default()),
            m_notifications: Rc::new(VecModel::default()),
            m_rows: Rc::new(VecModel::default()),
            m_drives: Rc::new(VecModel::default()),
            m_files: Rc::new(VecModel::default()),
            m_dialog: Rc::new(VecModel::default()),
            m_choice: Rc::new(VecModel::default()),
            m_keys: Rc::new(VecModel::default()),
        };
        ui.set_kb_keys(ModelRc::from(s.m_keys.clone()));
        ui.set_choice_options(ModelRc::from(s.m_choice.clone()));
        ui.set_dialog_options(ModelRc::from(s.m_dialog.clone()));
        ui.set_home_apps(ModelRc::from(s.m_home_apps.clone()));
        ui.set_all_apps(ModelRc::from(s.m_all_apps.clone()));
        ui.set_quick_tiles(ModelRc::from(s.m_quick.clone()));
        ui.set_quick_audio_options(ModelRc::from(s.m_quick_audio.clone()));
        ui.set_notifications(ModelRc::from(s.m_notifications.clone()));
        ui.set_detail_rows(ModelRc::from(s.m_rows.clone()));
        ui.set_files_drives(ModelRc::from(s.m_drives.clone()));
        ui.set_files_rows(ModelRc::from(s.m_files.clone()));
        let cats: Vec<NavEntry> =
            CATEGORIES.iter().map(|(l, i)| NavEntry { label: (*l).into(), icon: icon(i, ui) }).collect();
        ui.set_categories(ModelRc::new(VecModel::from(cats)));
        ui.set_version(format!("TV OS {} · development build", env!("CARGO_PKG_VERSION")).into());
        s
    }

    fn counts(&self) -> Counts {
        let mut setting_rows = [0; CAT_COUNT];
        for (c, n) in setting_rows.iter_mut().enumerate() {
            *n = self.build_rows(c).1.len();
        }
        Counts {
            home_apps: data::APPS.len() + 1,
            all_apps: data::APPS.len(),
            setting_rows,
            files_volumes: self.files.volumes.len(),
            files_rows: self.files.entries.len(),
            files_depth: self.files.path.len(),
            choice_enabled: match self.choice.clone() {
                Some(k) if self.nav.screen == Screen::Choice => {
                    self.choice_page(k).options.iter().map(|o| o.unavailable.is_none()).collect()
                }
                _ => vec![],
            },
            quick_audio: match self.nav.quick_audio {
                Some(_) => self.choice_page(ChoiceKind::AudioOutput).options.iter().map(|o| o.unavailable.is_none()).collect(),
                None => vec![],
            },
            notifications: self.notifications.len(),
            keyboard: keyboard::rows(self.keyboard.page(), self.keyboard.shift),
        }
    }

    /// Replace the display host (headless renders with a simulated TV).
    pub fn set_host(&mut self, host: Rc<dyn Host>) {
        self.host = host;
    }

    pub fn splash_done(&mut self) {
        self.nav.splash_done();
        self.sync();
    }

    /// Show a toast; it stays in the notification history.
    pub fn toast(&mut self, text: impl Into<String>, tone: i32) {
        let text = text.into();
        self.notifications.push_front(Notification {
            text: text.clone(),
            tone,
            at: unsafe { libc::time(std::ptr::null_mut()) },
            read: false,
        });
        self.notifications.truncate(NOTIFICATIONS_KEPT);
        self.toast = Some((text, tone, Instant::now() + Duration::from_secs(4)));
    }

    fn unread_notifications(&self) -> usize {
        self.notifications.iter().filter(|n| !n.read).count()
    }

    /// One remote action, from any source.
    pub fn action(&mut self, action: Action) {
        self.last_input = Instant::now();
        if self.asleep {
            // The first key only wakes the screen.
            self.asleep = false;
            self.host.set_blank(false);
            self.sync();
            return;
        }
        let quick_was_open = self.nav.quick_open;
        let counts = self.counts();
        let effects = self.nav.handle(action, &counts);
        for e in effects {
            self.apply(e);
        }
        // Seen in quick settings: read once the panel closes.
        if quick_was_open && !self.nav.quick_open {
            self.notifications.iter_mut().for_each(|n| n.read = true);
        }
        self.files_reconcile();
        // Home or Power closed "Keep this refresh rate?" without an answer.
        if self.mode_confirm.is_some() && !matches!(self.nav.dialog, Some(d) if d.kind == DialogKind::ConfirmMode) {
            self.mode_revert("Refresh rate not kept");
        }
        let counts = self.counts();
        self.nav.clamp(&counts);
        self.sync();
    }

    fn apply(&mut self, effect: Effect) {
        match effect {
            Effect::Moved => {}
            Effect::LaunchApp(i) => match data::APPS[i].builtin {
                Builtin::Settings => {
                    let c = self.counts();
                    self.nav.open_settings(CAT_DISPLAY, &c);
                }
                Builtin::Files => self.nav.open_files(),
            },
            Effect::ClearNotifications => self.notifications.clear(),
            Effect::QuickAudioOpen => {
                let current = self.choice_page(ChoiceKind::AudioOutput).current;
                self.nav.open_quick_audio(current);
            }
            Effect::QuickAudioChoose(i) => {
                let page = self.choice_page(ChoiceKind::AudioOutput);
                if let Some(ChoiceOption { value: ChoiceValue::AudioOutput(d), unavailable: None, .. }) = page.options.get(i) {
                    let id = d.and_then(|d| self.audio_device_list().get(d).map(|x| x.0.clone()));
                    if let Err(e) = self.store.update(|s| s.audio_output = id) {
                        self.toast(format!("Couldn't save settings: {e}"), 2);
                    }
                }
            }
            Effect::ActivateSetting { row, .. } => self.activate_row(row),
            Effect::PlayPause => {
                let cmd = if self.player.state == Some(PlaybackState::Playing) {
                    PlayerCommand::Pause
                } else {
                    PlayerCommand::Play
                };
                self.services.player(cmd);
                self.show_controls();
            }
            Effect::Seek(delta) => {
                let dur = self.player.info.as_ref().map(|i| i.duration_ms).unwrap_or(u64::MAX);
                let to = (self.player.position_ms as i64 + delta).clamp(0, dur as i64) as u64;
                self.player.position_ms = to;
                self.services.player(PlayerCommand::Seek { position_ms: to });
                self.show_controls();
            }
            Effect::PlayerControls => self.show_controls(),
            Effect::StopPlayback => self.stop_playback(),
            Effect::Sleep => self.sleep(true),
            Effect::Restart => self.init_request(InitRequest::Reboot),
            Effect::Poweroff => self.init_request(InitRequest::Poweroff),
            Effect::Volume(d) => self.cec(CecRequest::Volume { up: d > 0 }, ""),
            Effect::Mute => self.cec(CecRequest::Mute, ""),
            Effect::FilesOpen(i) => self.files_open(i),
            Effect::Choose(i) => self.choose(i),
            Effect::CloseSubPage => self.audio_page = None,
            Effect::KeyPress(r, c) => {
                let rows = keyboard::rows(self.keyboard.page(), self.keyboard.shift);
                if let Some(&(key, _)) = rows.get(r).and_then(|row| row.get(c)) {
                    self.keyboard_edit(key);
                }
            }
            // Leaving the screen drops the text: a password is never kept.
            Effect::KeyboardCancel => self.keyboard = KeyboardView::default(),
            Effect::ConfirmMode(true) => {
                if let Some(c) = self.mode_confirm.take() {
                    let saved = self.store.update(|s| {
                        s.ui_resolution = c.new_size;
                        s.ui_refresh_hz = c.new_hz;
                    });
                    match saved {
                        Ok(()) => self.toast(format!("Now {}", mode_change_label(c.previous, c.new_mode)), 0),
                        Err(e) => self.toast(format!("Couldn't save settings: {e}"), 2),
                    }
                }
            }
            Effect::ConfirmMode(false) => self.mode_revert("not kept"),
            Effect::FilesParent => {
                self.files.restore = self.files.path.pop();
                self.files_load();
            }
        }
    }

    // -------------------------------------------------------- choices ----

    /// Why HDR "Auto" can't work on this TV, if it can't.
    fn hdr_unavailable(&self) -> Option<String> {
        let d = self.host.display()?;
        (!d.hdr_pq && !d.hdr_hlg).then(|| "Your TV doesn't accept HDR: it reports neither HDR10 nor HLG.".into())
    }

    /// Why a frame-rate matching option can't work with this TV and GPU.
    fn frame_rate_unavailable(&self, m: FrameRateMatching) -> Option<String> {
        let disp = self.host.display();
        match m {
            FrameRateMatching::Always => {
                let d = disp?;
                let choices = tvos_display::modes::rates_at(&d.offered, d.ui_mode.size());
                (choices.len() <= 1).then(|| {
                    format!(
                        "Your TV offers only {} at {}, so there is no other rate to switch to.",
                        d.ui_mode.rate_label(),
                        d.ui_mode.size_label()
                    )
                })
            }
            FrameRateMatching::SeamlessOnly => {
                if !self.display_policy.as_ref().is_some_and(|p| p.refresh_matching.vrr) {
                    return Some("Turned off for this box in display-modes.toml.".into());
                }
                let Some(d) = disp else { return Some("No display is owned in this mode.".into()) };
                match (d.tv_vrr, d.vrr_capable) {
                    (_, true) if d.vrr().is_some() => None,
                    (None, _) => Some("Your TV doesn't report variable refresh rate (VRR).".into()),
                    (Some((lo, hi)), _) => Some(format!(
                        "Your TV supports VRR ({lo:.0}–{hi:.0} Hz), but the GPU driver can't drive it on this output."
                    )),
                }
            }
            FrameRateMatching::Off => None,
        }
    }

    /// The matching setting as it applies here: a saved option that can't
    /// work with this TV and GPU behaves, and shows, as Off. It stays saved
    /// for when the box is back on a TV and GPU where it works.
    fn effective_frame_rate_matching(&self) -> FrameRateMatching {
        let m = self.store.get().match_frame_rate;
        if self.frame_rate_unavailable(m).is_some() { FrameRateMatching::Off } else { m }
    }

    /// HDR as it applies here: Auto on a TV without HDR is Off.
    fn effective_hdr(&self) -> HdrMode {
        match self.store.get().hdr {
            HdrMode::Auto if self.hdr_unavailable().is_some() => HdrMode::Off,
            h => h,
        }
    }

    /// The rate Auto gives at `size`: Auto's own at its resolution, else
    /// the TV's rate closest to it.
    fn auto_at(d: &DisplayState, size: (u32, u32)) -> Option<Mode> {
        if size == d.auto_mode.size() {
            Some(d.auto_mode)
        } else {
            tvos_display::modes::closest_rate(&d.offered, size, d.auto_mode.refresh)
        }
    }

    /// Resolution options: Auto, then every resolution the TV offers,
    /// largest first. The refresh rate setting is kept where the TV offers
    /// it at the new resolution, else it goes back to Auto.
    fn resolution_options(&self) -> Vec<ChoiceOption> {
        let Some(d) = self.host.display() else { return vec![] };
        let hz = self.store.get().ui_refresh_hz;
        let at = |size: (u32, u32)| -> Option<(Option<f64>, Mode)> {
            let kept = hz.and_then(|hz| tvos_display::modes::find_refresh(&tvos_display::modes::rates_at(&d.offered, size), hz));
            match kept {
                Some(m) => Some((hz, m)),
                None => Some((None, Self::auto_at(&d, size)?)),
            }
        };
        let mut v = Vec::new();
        if let Some((hz, mode)) = at(d.auto_mode.size()) {
            v.push(ChoiceOption {
                label: format!("Auto · {}", d.auto_mode.size_label()),
                description: "Picked from what your TV offers, by display-modes.toml.".into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: None, hz, mode },
            });
        }
        for size in tvos_display::modes::resolutions(&d.offered) {
            let Some((hz, mode)) = at(size) else { continue };
            let rates = tvos_display::modes::rates_at(&d.offered, size);
            let top = rates.last().map(|m| m.rate_label()).unwrap_or_default();
            // 16:9 labels say "1080p"; the description gives the pixels.
            let mut description = if mode.size_label().ends_with('p') {
                format!("{} × {}, up to {top}", size.0, size.1)
            } else {
                format!("Up to {top}")
            };
            if d.native == Some(size) {
                description = format!("Your TV's native resolution. {description}");
            }
            if size.0 * 9 != size.1 * 16 {
                description.push_str(". Not 16:9: the menus keep their shape, with black bars");
            }
            v.push(ChoiceOption {
                label: mode.size_label(),
                description,
                unavailable: None,
                value: ChoiceValue::UiMode { size: Some(size), hz, mode },
            });
        }
        v
    }

    /// Refresh rate options: Auto, then every rate the TV offers at the
    /// UI's resolution, fastest first.
    fn refresh_options(&self) -> Vec<ChoiceOption> {
        let Some(d) = self.host.display() else { return vec![] };
        let size = d.ui_mode.size();
        let saved_size = self.store.get().ui_resolution;
        let mut v = Vec::new();
        if let Some(auto) = Self::auto_at(&d, size) {
            v.push(ChoiceOption {
                label: format!("Auto · {}", auto.rate_label()),
                description: "Picked from what your TV offers, by display-modes.toml.".into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: saved_size, hz: None, mode: auto },
            });
        }
        for mode in tvos_display::modes::rates_at(&d.offered, size).into_iter().rev() {
            let description = if mode.refresh < 40.0 { "Menus animate less smoothly at this rate." } else { "" };
            v.push(ChoiceOption {
                label: mode.rate_label(),
                description: description.into(),
                unavailable: None,
                value: ChoiceValue::UiMode { size: saved_size, hz: Some(mode.refresh), mode },
            });
        }
        v
    }

    /// Everything the Choice screen shows for one setting.
    fn choice_page(&self, kind: ChoiceKind) -> ChoicePage {
        if let ChoiceKind::Wifi(ssid) = &kind {
            return self.wifi_choice_page(ssid);
        }
        if let ChoiceKind::Bt(address) = &kind {
            return self.bt_choice_page(address);
        }
        let s = self.store.get();
        let at = self.host.display().map(|d| d.ui_mode.rate_label()).unwrap_or_else(|| "the Refresh rate setting".into());
        let opt = |label: &str, description: String, unavailable: Option<String>, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description,
            unavailable,
            value,
        };
        let (title, intro, options) = match kind {
            ChoiceKind::Hdr => (
                "HDR",
                "Whether the TV is switched to HDR for HDR video.",
                vec![
                    opt("Auto", "HDR only while HDR video plays. Menus stay SDR.".into(), self.hdr_unavailable(), ChoiceValue::Hdr(HdrMode::Auto)),
                    opt("Off", "Never switches the TV to HDR. HDR video is tone-mapped to SDR.".into(), None, ChoiceValue::Hdr(HdrMode::Off)),
                ],
            ),
            ChoiceKind::FrameRate => (
                "Match content frame rate",
                "How the output follows the frame rate of the video you watch.",
                vec![
                    opt(
                        "Always",
                        "Switches the TV to the video's frame rate, whatever it is. The screen goes black for a moment.".into(),
                        self.frame_rate_unavailable(FrameRateMatching::Always),
                        ChoiceValue::FrameRate(FrameRateMatching::Always),
                    ),
                    opt(
                        "Seamless only",
                        "Follows the video's frame rate with variable refresh rate (VRR), without a blackout. Never switches modes.".into(),
                        self.frame_rate_unavailable(FrameRateMatching::SeamlessOnly),
                        ChoiceValue::FrameRate(FrameRateMatching::SeamlessOnly),
                    ),
                    opt("Off", format!("Video plays at {at}, the Refresh rate setting."), None, ChoiceValue::FrameRate(FrameRateMatching::Off)),
                ],
            ),
            ChoiceKind::Surround => (
                "Surround sound",
                "What this device gets when a video has surround sound. Other devices keep their own setting.",
                [SurroundMode::Auto, SurroundMode::Pcm, SurroundMode::Stereo]
                    .into_iter()
                    .map(|m| opt(m.label(), surround_description(m).into(), None, ChoiceValue::Surround(m)))
                    .collect(),
            ),
            ChoiceKind::AudioDelay => (
                "Audio delay",
                "Moves this device's sound later (+) or earlier (−) than the picture, to fix lip sync. Other devices keep their own delay.",
                (tvos_settings::AUDIO_DELAY_MIN_MS..=tvos_settings::AUDIO_DELAY_MAX_MS)
                    .step_by(tvos_settings::AUDIO_DELAY_STEP_MS as usize)
                    .map(|ms| {
                        let d = match ms {
                            0 => "In step with the picture, as the device reports it.",
                            _ => "",
                        };
                        opt(&delay_label(ms), d.into(), None, ChoiceValue::AudioDelay(ms))
                    })
                    .collect(),
            ),
            ChoiceKind::AudioOutput => {
                let list = self.audio_device_list();
                let latest = self.audio.as_ref().and_then(|a| {
                    // What Auto picks: audiod's choice when no device is preferred.
                    if s.audio_output.is_none() { a.active.clone() } else { None }
                });
                let auto_name = latest.and_then(|id| list.iter().find(|d| d.0 == id).map(|d| d.1.clone()));
                let mut v = vec![opt(
                    &match auto_name {
                        Some(n) => format!("Auto · {n}"),
                        None => "Auto".into(),
                    },
                    "The device plugged in last.".into(),
                    None,
                    ChoiceValue::AudioOutput(None),
                )];
                for (i, (_, name, out)) in list.iter().enumerate() {
                    let kind = out.as_ref().map(|o| kind_label(o.kind)).unwrap_or("");
                    v.push(opt(
                        name,
                        kind.into(),
                        out.is_none().then(|| "Not connected. Plug it in to choose it.".to_string()),
                        ChoiceValue::AudioOutput(Some(i)),
                    ));
                }
                ("Audio output", "Where sound goes. Each device keeps its own settings.", v)
            }
            ChoiceKind::ScreenSaver => (
                "Screen saver",
                "Turns the screen off when nothing happens for a while. Playing video keeps it on.",
                SCREEN_SAVER_STEPS
                    .iter()
                    .map(|&m| match m {
                        0 => opt("Never", "The screen stays on.".into(), None, ChoiceValue::ScreenSaver(0)),
                        m => opt(&format!("After {m} min"), String::new(), None, ChoiceValue::ScreenSaver(m)),
                    })
                    .collect(),
            ),
            ChoiceKind::Wifi(_) | ChoiceKind::Bt(_) => unreachable!("handled above"),
            ChoiceKind::Resolution => (
                "Resolution",
                "What the box and its menus run at, from the resolutions your TV offers. The menus are scaled to fit. You'll be asked to confirm a new resolution; if the screen stays black, it comes back by itself.",
                self.resolution_options(),
            ),
            ChoiceKind::RefreshRate => (
                "Refresh rate",
                "What the box and its menus run at, from the rates your TV offers at this resolution. Video may switch to its own rate (Match content frame rate) and comes back to this one. You'll be asked to confirm a new rate; if the screen stays black, it comes back by itself.",
                self.refresh_options(),
            ),
        };
        let current_value = match kind {
            ChoiceKind::Hdr => Some(ChoiceValue::Hdr(self.effective_hdr())),
            ChoiceKind::FrameRate => Some(ChoiceValue::FrameRate(self.effective_frame_rate_matching())),
            ChoiceKind::Surround => self.audio_page.as_ref().map(|id| ChoiceValue::Surround(s.audio_device(id).surround)),
            ChoiceKind::AudioDelay => self.audio_page.as_ref().map(|id| ChoiceValue::AudioDelay(s.audio_device(id).delay_ms)),
            ChoiceKind::AudioOutput => Some(ChoiceValue::AudioOutput(
                s.audio_output.as_ref().and_then(|p| self.audio_device_list().iter().position(|d| &d.0 == p)),
            )),
            ChoiceKind::ScreenSaver => Some(ChoiceValue::ScreenSaver(s.screen_saver_minutes)),
            ChoiceKind::Resolution | ChoiceKind::RefreshRate | ChoiceKind::Wifi(_) | ChoiceKind::Bt(_) => None, // below / above
        };
        let current = match kind {
            // Auto (first) unless a setting is saved; then the option giving
            // the mode on screen.
            ChoiceKind::Resolution | ChoiceKind::RefreshRate => {
                let saved = if kind == ChoiceKind::Resolution { s.ui_resolution.is_some() } else { s.ui_refresh_hz.is_some() };
                let ui = self.host.display().map(|d| d.ui_mode);
                let same = |o: &ChoiceOption| match o.value {
                    ChoiceValue::UiMode { mode, .. } if kind == ChoiceKind::Resolution => Some(mode.size()) == ui.map(|u| u.size()),
                    ChoiceValue::UiMode { mode, .. } => Some(mode) == ui,
                    _ => false,
                };
                if saved { options.iter().skip(1).position(same).map(|i| i + 1).unwrap_or(0) } else { 0 }
            }
            _ => options.iter().position(|o| Some(o.value) == current_value).unwrap_or(0),
        };
        ChoicePage { title: title.into(), intro: intro.into(), options, current }
    }

    fn open_choice(&mut self, kind: ChoiceKind) {
        let page = self.choice_page(kind.clone());
        self.choice = Some(kind);
        // Action lists (Wi-Fi) have no current option: focus the first.
        self.nav.open_choice(if page.current == usize::MAX { 0 } else { page.current });
    }

    fn choose(&mut self, i: usize) {
        let Some(kind) = self.choice.clone() else { return };
        let ssid = match &kind {
            ChoiceKind::Wifi(s) | ChoiceKind::Bt(s) => s.clone(),
            _ => String::new(),
        };
        let page = self.choice_page(kind);
        let Some(o) = page.options.get(i) else { return };
        if o.unavailable.is_some() {
            return;
        }
        let res = match o.value {
            ChoiceValue::Hdr(v) => self.store.update(|s| s.hdr = v),
            ChoiceValue::FrameRate(v) => self.store.update(|s| s.match_frame_rate = v),
            ChoiceValue::Surround(v) => self.update_audio_device(|d| d.surround = v),
            ChoiceValue::AudioDelay(v) => self.update_audio_device(|d| d.delay_ms = v),
            ChoiceValue::AudioOutput(i) => {
                let id = i.and_then(|i| self.audio_device_list().get(i).map(|d| d.0.clone()));
                self.store.update(|s| s.audio_output = id)
            }
            ChoiceValue::ScreenSaver(v) => self.store.update(|s| s.screen_saver_minutes = v),
            ChoiceValue::UiMode { size, hz, mode } => {
                if i != page.current {
                    self.pick_mode(size, hz, mode);
                }
                Ok(())
            }
            ChoiceValue::WifiConnect => {
                self.net_request(NetRequest::WifiConnect { ssid: ssid.clone(), passphrase: None });
                self.toast(format!("Connecting to {ssid}…"), 1);
                Ok(())
            }
            ChoiceValue::WifiDisconnect => {
                self.net_request(NetRequest::WifiDisconnect);
                Ok(())
            }
            ChoiceValue::BtConnect => {
                self.bt_request(BtRequest::Connect { address: ssid.clone() });
                Ok(())
            }
            ChoiceValue::BtDisconnect => {
                self.bt_request(BtRequest::Disconnect { address: ssid.clone() });
                Ok(())
            }
            ChoiceValue::BtForget => {
                let name = self.bt_device(&ssid).map(|d| d.name.clone()).unwrap_or(ssid.clone());
                self.bt_request(BtRequest::Forget { address: ssid.clone() });
                self.toast(format!("{name} forgotten"), 1);
                Ok(())
            }
            ChoiceValue::WifiForget => {
                self.net_request(NetRequest::WifiForget { ssid: ssid.clone() });
                self.toast(format!("{ssid} forgotten"), 1);
                Ok(())
            }
        };
        if let Err(e) = res {
            self.toast(format!("Couldn't save settings: {e}"), 2);
        }
    }

    // ----------------------------------------------------------- wi-fi ----

    /// A request to netd; only a refusal comes back here (the outcome of a
    /// connection attempt arrives with the status).
    fn net_request(&self, req: NetRequest) {
        let ui = self.ui.clone();
        self.services.request::<_, NetResponse>("netd", req, move |r| {
            let msg = match r {
                Ok(NetResponse::Error { message }) => Some(message),
                Err(e) => Some(format!("Network service unavailable: {e}")),
                _ => None,
            };
            if let Some(text) = msg {
                let _ = ui.upgrade_in_event_loop(move |_| {
                    crate::with_shell(|s| {
                        s.toast(text, 2);
                        s.sync();
                    });
                });
            }
        });
    }

    // ------------------------------------------------------- bluetooth ----

    /// A request to btd; only a refusal comes back here (pairing and
    /// connection outcomes arrive with the status).
    fn bt_request(&self, req: BtRequest) {
        let ui = self.ui.clone();
        // Scans start and stop by themselves with the page: no toast.
        let quiet = matches!(req, BtRequest::Scan { .. });
        self.services.request::<_, BtResponse>("btd", req, move |r| {
            if quiet {
                return;
            }
            let msg = match r {
                Ok(BtResponse::Error { message }) => Some(message),
                Err(e) => Some(format!("Bluetooth service unavailable: {e}")),
                _ => None,
            };
            if let Some(text) = msg {
                let _ = ui.upgrade_in_event_loop(move |_| {
                    crate::with_shell(|s| {
                        s.toast(text, 2);
                        s.sync();
                    });
                });
            }
        });
    }

    fn bt_device(&self, address: &str) -> Option<&BtDevice> {
        self.bt.as_ref()?.devices.iter().find(|d| d.address == address)
    }

    /// New status from btd: say what connected, what failed, and what code
    /// to type.
    fn bt_changed(&mut self, new: Option<BtStatus>) {
        let mut toasts = Vec::new();
        if let (Some(old), Some(new)) = (&self.bt, &new) {
            for d in new.devices.iter().filter(|d| d.paired) {
                let was = old.devices.iter().find(|o| o.address == d.address);
                match (was.map(|o| o.connected), d.connected) {
                    (Some(false) | None, true) => toasts.push((format!("{} connected", d.name), 0)),
                    (Some(true), false) => toasts.push((format!("{} disconnected", d.name), 1)),
                    _ => {}
                }
            }
            if let Some(p) = &new.prompt {
                if old.prompt.as_ref() != Some(p) {
                    toasts.push((format!("Type {} on {}, then press Enter", p.code, p.name), 1));
                }
            }
        }
        for (text, tone) in toasts {
            self.toast(text, tone);
        }
        if let Some(e) = new.as_ref().and_then(|b| b.last_error.as_ref()) {
            if e.seq > self.bt_error_seq {
                // The first status after (re)connecting to btd: an old
                // failure, already shown or not worth showing now.
                if self.bt.is_some() {
                    self.toast(format!("{}: {}", e.name, e.message), 2);
                }
                self.bt_error_seq = e.seq;
            }
        }
        self.bt = new;
    }

    fn bt_choice_page(&self, address: &str) -> ChoicePage {
        let dev = self.bt_device(address);
        let opt = |label: &str, description: &str, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description: description.into(),
            unavailable: None,
            value,
        };
        let mut options = Vec::new();
        if dev.is_some_and(|d| d.connected) {
            options.push(opt("Disconnect", "Stays paired: it connects again when switched on.", ChoiceValue::BtDisconnect));
        } else {
            options.push(opt("Connect", "Switch the device on first.", ChoiceValue::BtConnect));
        }
        options.push(opt(
            "Forget this device",
            "Removes the pairing. To use it again, pair it again from the list.",
            ChoiceValue::BtForget,
        ));
        let (title, intro) = match dev {
            Some(d) => (d.name.clone(), bt_device_summary(d)),
            None => (address.to_string(), "Paired".into()),
        };
        ChoicePage { title, intro, options, current: usize::MAX }
    }

    fn bt_rows(&self, ui: &AppWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let info = |label: &str, value: &str, description: &str, header: &str, tone: i32| {
            let mut r = row(label, value);
            r.kind = 2;
            r.tone = tone;
            r.description = description.into();
            r.header = header.into();
            (r, RowId::Info)
        };
        let usb = info(
            "USB remotes, keyboards and controllers",
            "Plug and play",
            "They work as soon as they're plugged in. Buttons are mapped by policy/keymaps/evdev.toml.",
            "USB",
            0,
        );
        let Some(bt) = &self.bt else {
            let (r, i) = info("Bluetooth", "Service not running", "btd isn't reachable, so Bluetooth devices can't be paired.", "BLUETOOTH", 3);
            rows.extend([r, usb.0]);
            ids.extend([i, usb.1]);
            return (rows, ids);
        };
        let Some(adapter) = &bt.adapter else {
            let (r, i) = info("Bluetooth", "No adapter", "This box has no Bluetooth adapter that TV OS supports.", "BLUETOOTH", 0);
            rows.extend([r, usb.0]);
            ids.extend([i, usb.1]);
            return (rows, ids);
        };
        if let Some(p) = &bt.prompt {
            let (mut r, i) = info(&format!("Type {} on {}", p.code, p.name), "", "Then press Enter on it to finish pairing.", "PAIRING", 1);
            r.icon = icon("keyboard", ui);
            rows.push(r);
            ids.push(i);
        }
        let device_icon = |d: &BtDevice| {
            icon(
                match d.kind {
                    BtDeviceKind::Controller => "gamepad",
                    BtDeviceKind::Headphones => "headphones",
                    BtDeviceKind::Speaker => "volume",
                    BtDeviceKind::Keyboard => "keyboard",
                    BtDeviceKind::Remote => "remote",
                    _ => "bluetooth",
                },
                ui,
            )
        };
        let paired: Vec<&BtDevice> = bt.devices.iter().filter(|d| d.paired).collect();
        for (n, d) in paired.iter().enumerate() {
            let state = if d.busy {
                "Connecting…".to_string()
            } else if d.connected {
                "Connected".to_string()
            } else {
                "Not connected".to_string()
            };
            let mut r = row(&d.name, match d.battery {
                Some(b) if d.connected => format!("{state} · {b}%"),
                _ => state,
            });
            r.kind = 0;
            r.tone = if d.connected { 1 } else { 0 };
            r.icon = device_icon(d);
            r.description = bt_kind_label(d.kind).into();
            if n == 0 {
                r.header = "PAIRED DEVICES".into();
            }
            rows.push(r);
            ids.push(RowId::BtDevice(d.address.clone()));
        }
        let found: Vec<&BtDevice> = bt.devices.iter().filter(|d| !d.paired).collect();
        for (n, d) in found.iter().enumerate() {
            let mut r = row(&d.name, if d.busy { "Pairing…" } else { "" });
            r.kind = 0;
            r.icon = device_icon(d);
            r.description = match d.rssi {
                Some(dbm) => format!("{} · {}", bt_kind_label(d.kind), signal_label(dbm)),
                None => bt_kind_label(d.kind).into(),
            }
            .into();
            if n == 0 {
                r.header = "PAIR A NEW DEVICE".into();
            }
            rows.push(r);
            ids.push(RowId::BtPair(d.address.clone()));
        }
        let mut r = row("Search for devices", if adapter.discovering { "Searching…" } else { "" });
        r.kind = 3;
        r.icon = icon("search", ui);
        r.description = "Put the device in pairing mode first: on an Xbox controller, hold the pair button until the logo flashes fast; \
             on a PlayStation controller, hold Create (or Share) and PS; headphones: see their manual."
            .into();
        if found.is_empty() {
            r.header = "PAIR A NEW DEVICE".into();
        }
        rows.push(r);
        ids.push(RowId::BtScan);
        let (mut r, i) = info("This box", &adapter.name, &format!("Bluetooth address {}", adapter.address), "", 0);
        r.header = "ABOUT".into();
        rows.extend([r, usb.0]);
        ids.extend([i, usb.1]);
        (rows, ids)
    }

    fn wifi(&self) -> Option<&WifiStatus> {
        self.net.as_ref()?.wifi.as_ref()
    }

    fn wifi_choice_page(&self, ssid: &str) -> ChoicePage {
        let net = self.wifi().and_then(|w| w.networks.iter().find(|n| n.ssid == ssid));
        let connected = net.is_some_and(|n| n.connected);
        let opt = |label: &str, description: &str, value: ChoiceValue| ChoiceOption {
            label: label.into(),
            description: description.into(),
            unavailable: None,
            value,
        };
        let mut options = Vec::new();
        if connected {
            options.push(opt("Disconnect", "Stays saved: join it again from the list.", ChoiceValue::WifiDisconnect));
        } else {
            options.push(opt("Connect", "Uses the saved password.", ChoiceValue::WifiConnect));
        }
        options.push(opt(
            "Forget this network",
            "Deletes its saved password. The box won't join it by itself again.",
            ChoiceValue::WifiForget,
        ));
        let intro = match net {
            Some(n) if n.connected => format!("Connected · {}", signal_label(n.signal_dbm)),
            Some(n) => format!("Saved · {}", signal_label(n.signal_dbm)),
            None => "Saved · out of range".into(),
        };
        ChoicePage { title: ssid.into(), intro, options, current: usize::MAX }
    }

    /// OK on a Wi-Fi network in Settings.
    fn wifi_pick(&mut self, ssid: &str) {
        let Some(net) = self.wifi().and_then(|w| w.networks.iter().find(|n| n.ssid == ssid)).cloned() else {
            return self.toast(format!("{ssid} is out of range"), 2);
        };
        if net.known || net.connected {
            return self.open_choice(ChoiceKind::Wifi(ssid.into()));
        }
        match net.security {
            WifiSecurity::Open => {
                self.net_request(NetRequest::WifiConnect { ssid: ssid.into(), passphrase: None });
                self.toast(format!("Connecting to {ssid}…"), 1);
            }
            WifiSecurity::Psk => {
                self.keyboard = KeyboardView { ssid: ssid.into(), ..Default::default() };
                self.nav.open_keyboard();
            }
            WifiSecurity::Enterprise => self.toast("Enterprise (802.1X) networks aren't supported yet", 1),
            WifiSecurity::Wep => self.toast("WEP networks aren't supported: WEP is no longer secure", 1),
        }
    }

    // -------------------------------------------------------- keyboard ----

    /// A key event from a device backend: on the keyboard screen, keys that
    /// type characters type them; everything else is a remote action.
    pub fn input(&mut self, ev: tvos_input::InputEvent) {
        let typing =
            self.nav.screen == Screen::Keyboard && self.nav.dialog.is_none() && !self.nav.quick_open && !self.asleep;
        if typing && !ev.repeat {
            if ev.erase {
                return self.keyboard_edit(Key::Erase);
            }
            if ev.submit {
                return self.keyboard_edit(Key::Done);
            }
            if let Some(c) = ev.text {
                return self.keyboard_edit(Key::Char(c));
            }
        }
        if let Some(a) = ev.action {
            self.action(a);
        }
    }

    /// Characters typed on a desktop keyboard or by a headless script.
    pub fn type_text(&mut self, text: &str) -> bool {
        if self.nav.screen != Screen::Keyboard {
            return false;
        }
        for c in text.chars() {
            self.keyboard_edit(Key::Char(c));
        }
        true
    }

    fn keyboard_edit(&mut self, key: Key) {
        self.last_input = Instant::now();
        let kb = &mut self.keyboard;
        kb.error = None;
        let full = kb.text.chars().count() >= keyboard::MAX_PASSPHRASE;
        match key {
            Key::Char(c) => {
                if !full {
                    kb.text.push(c);
                }
                kb.shift = false;
            }
            Key::Space => {
                if !full {
                    kb.text.push(' ');
                }
            }
            Key::Erase => {
                kb.text.pop();
            }
            Key::Shift => kb.shift = !kb.shift,
            Key::Page => {
                kb.symbols = !kb.symbols;
                kb.shift = false;
            }
            Key::Reveal => kb.reveal = !kb.reveal,
            Key::Done => {
                if kb.text.chars().count() < keyboard::MIN_PASSPHRASE {
                    kb.error = Some(format!("Wi-Fi passwords have at least {} characters.", keyboard::MIN_PASSPHRASE));
                } else {
                    let ssid = kb.ssid.clone();
                    let passphrase = std::mem::take(&mut kb.text);
                    self.keyboard = KeyboardView::default();
                    self.nav.close_keyboard();
                    self.net_request(NetRequest::WifiConnect { ssid: ssid.clone(), passphrase: Some(passphrase) });
                    self.toast(format!("Connecting to {ssid}…"), 1);
                }
            }
        }
        let c = self.counts();
        self.nav.clamp(&c);
        self.sync();
    }

    fn dialog_content(&self, kind: DialogKind) -> (String, String, Vec<DialogOption>) {
        let opt = |label: String, danger: bool, selected: bool| DialogOption { label: label.into(), danger, selected };
        match kind {
            DialogKind::Power => (
                "Power".into(),
                "Sleep turns the screen off and keeps the box ready. Restart takes about ten seconds.".into(),
                vec![
                    opt("Sleep".into(), false, false),
                    opt("Restart".into(), false, false),
                    opt("Power off".into(), true, false),
                    opt("Cancel".into(), false, false),
                ],
            ),
            DialogKind::ConfirmMode => {
                let Some(c) = &self.mode_confirm else { return (String::new(), String::new(), vec![]) };
                let left = c.deadline.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32;
                (
                    format!("Keep {}?", mode_change_label(c.previous, c.new_mode)),
                    format!("Going back to {} in {left} s.", mode_change_label(c.new_mode, c.previous)),
                    vec![opt("Keep".into(), false, false), opt("Go back".into(), false, false)],
                )
            }
        }
    }

    /// Try a resolution or refresh rate (from the Choice screen) and ask to
    /// keep it.
    fn pick_mode(&mut self, size: Option<(u32, u32)>, hz: Option<f64>, mode: Mode) {
        let Some(previous) = self.host.display().map(|d| d.ui_mode) else { return };
        if mode == previous {
            // Same signal (e.g. Auto is 60 Hz and 60 Hz was picked): nothing
            // to confirm, just remember the choice.
            let saved = self.store.update(|s| {
                s.ui_resolution = size;
                s.ui_refresh_hz = hz;
            });
            if let Err(e) = saved {
                self.toast(format!("Couldn't save settings: {e}"), 2);
            }
            return;
        }
        // Playback may have left the output at a content rate.
        self.revert_mode_at = None;
        self.mode_switched = false;
        match self.host.set_ui_mode(mode) {
            Ok(()) => {
                log::info!("display: trying {} (was {})", mode.label(), previous.label());
                self.mode_confirm = Some(ModeConfirm {
                    previous,
                    new_mode: mode,
                    new_size: size,
                    new_hz: hz,
                    deadline: Instant::now() + Duration::from_secs(MODE_CONFIRM_SECS),
                });
                self.nav.dialog = Some(Dialog { kind: DialogKind::ConfirmMode, focus: CONFIRM_REVERT });
            }
            Err(e) => self.toast(format!("The TV refused {}: {e}", mode_change_label(previous, mode)), 2),
        }
    }

    /// Go back to the refresh rate from before the pending change.
    fn mode_revert(&mut self, why: &str) {
        let Some(c) = self.mode_confirm.take() else { return };
        if self.nav.dialog.is_some_and(|d| d.kind == DialogKind::ConfirmMode) {
            self.nav.dialog = None;
        }
        match self.host.set_ui_mode(c.previous) {
            Ok(()) => {
                log::info!("display: back to {} ({why})", c.previous.label());
                self.toast(format!("Back to {}", mode_change_label(c.new_mode, c.previous)), 1);
            }
            Err(e) => self.toast(format!("Couldn't go back to {}: {e}", mode_change_label(c.new_mode, c.previous)), 2),
        }
    }

    // ----------------------------------------------------------- files ----

    fn files_open(&mut self, i: usize) {
        let Some(e) = self.files.entries.get(i).cloned() else { return };
        match e.kind {
            files::Kind::Folder => {
                self.files.path.push(e.name);
                self.files.restore = None;
                self.nav.files_row = 0;
                self.files_load();
            }
            files::Kind::Video | files::Kind::Audio => {
                let Some(Volume { state: VolumeState::Mounted { path, .. }, .. }) = self.files_volume().cloned() else { return };
                let mut file = std::path::PathBuf::from(path);
                file.extend(&self.files.path);
                file.push(&e.name);
                let drive = self.files_volume().map(files::volume_name).unwrap_or_default();
                let folder = self.files.path.last().cloned();
                let now = NowPlaying {
                    title: std::path::Path::new(&e.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(e.name.clone()),
                    subtitle: match folder {
                        Some(f) => format!("{drive} · {f}"),
                        None => drive,
                    },
                };
                self.start_playback(format!("file://{}", file.display()), now);
            }
            files::Kind::Image => self.toast("Viewing photos isn't in this build", 1),
            files::Kind::Subtitle | files::Kind::Other => self.toast("TV OS can't open this kind of file", 1),
        }
    }

    fn files_volume(&self) -> Option<&Volume> {
        self.files.volumes.get(self.nav.files_volume)
    }

    /// Keep the loaded folder in step with the focused drive. Called after
    /// every input and update; loads only while Files is on screen.
    fn files_reconcile(&mut self) {
        if self.nav.screen != Screen::Files {
            return;
        }
        let want = self.files_volume().map(|v| v.id.clone());
        if want != self.files.volume_id {
            self.files.volume_id = want;
            self.files.path.clear();
            self.files.restore = None;
            self.nav.files_row = 0;
            self.files_load();
        }
    }

    /// (Re)load the current folder of the current drive.
    fn files_load(&mut self) {
        self.files.generation += 1;
        let generation = self.files.generation;
        self.files.entries.clear();
        self.files.error = None;
        self.files.scroll = 0.0;
        let dir = match self.files_volume().map(|v| &v.state) {
            Some(VolumeState::Mounted { path, .. }) => {
                let mut p = std::path::PathBuf::from(path);
                p.extend(&self.files.path);
                p
            }
            _ => {
                self.files.loading = None;
                return;
            }
        };
        self.files.loading = Some((generation, Instant::now()));
        if self.files_sync {
            let r = files::list_dir(&dir).map_err(|e| e.to_string());
            self.files_loaded(generation, r);
            return;
        }
        let ui = self.ui.clone();
        std::thread::Builder::new()
            .name("files".into())
            .spawn(move || {
                let r = files::list_dir(&dir).map_err(|e| e.to_string());
                let _ = ui.upgrade_in_event_loop(move |_| {
                    crate::with_shell(|s| {
                        s.files_loaded(generation, r);
                        s.sync();
                    });
                });
            })
            .expect("spawn");
    }

    fn files_loaded(&mut self, generation: u64, r: Result<Vec<files::Entry>, String>) {
        if generation != self.files.generation {
            return; // a newer folder was opened meanwhile
        }
        self.files.loading = None;
        match r {
            Ok(entries) => self.files.entries = entries,
            Err(e) => {
                log::warn!("files: {e}");
                self.files.error = Some(e);
            }
        }
        if let Some(name) = self.files.restore.take() {
            if let Some(i) = self.files.entries.iter().position(|e| e.name == name) {
                self.nav.files_row = i;
            }
        }
        let c = self.counts();
        self.nav.clamp(&c);
    }

    fn volumes_changed(&mut self, volumes: Vec<Volume>) {
        if self.files.seen {
            // One stick can carry several partitions: one toast for all.
            let names = |v: Vec<String>| match v.len() {
                1 => v[0].clone(),
                _ => format!("{} and {}", v[..v.len() - 1].join(", "), v[v.len() - 1]),
            };
            let added: Vec<&Volume> = volumes.iter().filter(|v| !self.files.volumes.iter().any(|o| o.id == v.id)).collect();
            let removed: Vec<String> = self
                .files
                .volumes
                .iter()
                .filter(|o| !volumes.iter().any(|v| v.id == o.id))
                .map(files::volume_name)
                .collect();
            let (ok, bad): (Vec<&Volume>, Vec<&Volume>) =
                added.into_iter().partition(|v| v.state != VolumeState::Unsupported);
            if !removed.is_empty() {
                let verb = if removed.len() == 1 { "was" } else { "were" };
                self.toast(format!("{} {verb} removed", names(removed)), 1);
            }
            if let Some(v) = bad.first() {
                self.toast(format!("{}: {} drives aren't supported", files::volume_name(v), v.format), 2);
            }
            if !ok.is_empty() {
                self.toast(format!("{} connected", names(ok.iter().map(|v| files::volume_name(v)).collect())), 0);
            }
        }
        self.files.seen = true;
        // Keep focus on the same drive when others come and go.
        let focused = self.files_volume().map(|v| v.id.clone());
        self.files.volumes = volumes;
        if let Some(id) = focused {
            match self.files.volumes.iter().position(|v| v.id == id) {
                Some(i) => self.nav.files_volume = i,
                None => {
                    self.nav.files_in_list = false;
                    self.nav.files_volume = 0;
                }
            }
        }
        self.files_reconcile();
    }

    /// Scroll the listing so the focused row keeps one row of context.
    fn files_scroll(&mut self) -> f32 {
        let n = self.files.entries.len();
        let content = n as f32 * FILES_PITCH - 8.0 + 32.0;
        let max = (content - FILES_VIEWPORT).max(0.0);
        let top = self.nav.files_row as f32 * FILES_PITCH;
        let mut s = self.files.scroll;
        if top + 88.0 + FILES_PITCH > s + FILES_VIEWPORT {
            s = top + 88.0 + FILES_PITCH - FILES_VIEWPORT;
        }
        if top - FILES_PITCH < s {
            s = top - FILES_PITCH;
        }
        self.files.scroll = s.clamp(0.0, max);
        self.files.scroll
    }

    fn show_controls(&mut self) {
        self.player.controls_until = Some(Instant::now() + Duration::from_secs(4));
    }

    /// Everything that plays goes through here: one player, one screen.
    fn start_playback(&mut self, uri: String, now: NowPlaying) {
        if !self.player.connected && !self.try_player() {
            self.toast("The player service isn't running", 2);
            return;
        }
        self.player.now = Some(now);
        self.player.stats = None;
        self.player.display_note = String::new();
        self.player.info = None;
        self.player.state = Some(PlaybackState::Opening);
        self.player.position_ms = 0;
        // Frames are made at the screen's size.
        if let Some(d) = self.host.display() {
            self.services.player(PlayerCommand::Output { width: d.mode.width, height: d.mode.height });
        }
        self.services.player(PlayerCommand::Open { uri });
        self.revert_mode_at = None;
        self.nav.open_player();
        self.show_controls();
    }

    /// The player connection is lazy; treat "never tried" as available.
    fn try_player(&self) -> bool {
        tvos_ipc::socket_path("player").exists()
    }

    fn stop_playback(&mut self) {
        self.services.player(PlayerCommand::Stop);
        self.host.video(None);
        self.player.video = false;
        self.player.state = None;
        self.player.info = None;
        self.nav.leave_player();
        if self.vrr_on {
            // No blackout to avoid: back to the fixed refresh rate at once.
            if let Err(e) = self.host.set_vrr(false) {
                log::warn!("display: can't turn VRR off: {e}");
            }
            self.vrr_on = false;
        }
        if self.mode_switched {
            // Stay in the playback mode for a moment: the next episode may start.
            let linger = self.display_policy.as_ref().map(|p| p.refresh_matching.linger_secs).unwrap_or(8);
            self.revert_mode_at = Some(Instant::now() + Duration::from_secs(linger as u64));
        }
    }

    fn sleep(&mut self, cec_standby: bool) {
        self.asleep = true;
        self.host.set_blank(true);
        if cec_standby {
            self.cec(CecRequest::Standby, "");
        }
    }

    fn cec(&mut self, req: CecRequest, ok_text: &'static str) {
        let ui = self.ui.clone();
        self.services.request::<_, CecResponse>("cecd", req, move |r| {
            let msg = match r {
                Ok(CecResponse::Ok) if !ok_text.is_empty() => Some((ok_text.to_string(), 0)),
                Ok(CecResponse::Ok) => None,
                Ok(CecResponse::Error { message }) => Some((message, 2)),
                Ok(_) => None,
                Err(_) => Some(("No HDMI-CEC connection to the TV".to_string(), 2)),
            };
            if let Some((text, tone)) = msg {
                let _ = ui.upgrade_in_event_loop(move |_| {
                    crate::with_shell(|s| {
                        s.toast(text, tone);
                        s.sync();
                    });
                });
            }
        });
    }

    fn init_request(&mut self, req: InitRequest) {
        let ui = self.ui.clone();
        self.services.request::<_, InitResponse>("init", req, move |r| {
            let text = match r {
                Ok(InitResponse::Ok) => return,
                Ok(InitResponse::Error { message }) => message,
                Ok(_) => return,
                Err(_) => "init isn't reachable (desktop mode?)".to_string(),
            };
            let _ = ui.upgrade_in_event_loop(move |_| {
                crate::with_shell(|s| {
                    s.toast(text, 2);
                    s.sync();
                });
            });
        });
    }

    fn activate_row(&mut self, row: usize) {
        let Some(id) = self.rows.get(row).cloned() else { return };
        let res = match id {
            RowId::Info => Ok(()),
            RowId::Hdr => {
                self.open_choice(ChoiceKind::Hdr);
                Ok(())
            }
            RowId::FrameRate => {
                self.open_choice(ChoiceKind::FrameRate);
                Ok(())
            }
            RowId::AudioOutput => {
                self.open_choice(ChoiceKind::AudioOutput);
                Ok(())
            }
            RowId::AudioDevice(id) => {
                self.audio_page = Some(id.clone());
                self.nav.open_sub_page();
                Ok(())
            }
            RowId::DeviceDelay => {
                self.open_choice(ChoiceKind::AudioDelay);
                Ok(())
            }
            RowId::DevicePassthrough(fmt) => {
                let Some(id) = self.audio_page.clone() else { return };
                if self.store.get().audio_device(&id).surround != SurroundMode::Auto {
                    self.toast("Passthrough needs Surround sound set to Auto", 1);
                    Ok(())
                } else {
                    self.update_audio_device(|d| {
                        if let Some(i) = d.passthrough_off.iter().position(|f| f == &fmt) {
                            d.passthrough_off.remove(i);
                        } else {
                            d.passthrough_off.push(fmt.clone());
                        }
                    })
                }
            }
            RowId::DeviceForget => {
                let Some(id) = self.audio_page.take() else { return };
                let name = self.store.get().audio_device(&id).name;
                let r = self.store.update(|s| {
                    s.audio_devices.remove(&id);
                    if s.audio_output.as_ref() == Some(&id) {
                        s.audio_output = None;
                    }
                });
                self.nav.settings_row = self.nav.settings_sub.take().unwrap_or(0);
                self.toast(format!("{name} forgotten"), 1);
                r
            }
            RowId::DeviceSurround => {
                self.open_choice(ChoiceKind::Surround);
                Ok(())
            }
            RowId::ScreenSaver => {
                self.open_choice(ChoiceKind::ScreenSaver);
                Ok(())
            }
            RowId::ReduceMotion => self.store.update(|s| s.reduce_motion = !s.reduce_motion),
            RowId::TakeOverInput => self.store.update(|s| s.cec_take_over_input = !s.cec_take_over_input),
            RowId::WifiNetwork(ssid) => {
                self.wifi_pick(&ssid);
                Ok(())
            }
            RowId::WifiScan => {
                self.net_request(NetRequest::WifiScan);
                Ok(())
            }
            RowId::BtDevice(address) => {
                self.open_choice(ChoiceKind::Bt(address));
                Ok(())
            }
            RowId::BtPair(address) => {
                let name = self.bt_device(&address).map(|d| d.name.clone()).unwrap_or(address.clone());
                self.bt_request(BtRequest::Pair { address });
                self.toast(format!("Pairing with {name}…"), 1);
                Ok(())
            }
            RowId::BtScan => {
                self.bt_scan = Some(Instant::now());
                self.bt_request(BtRequest::Scan { on: true });
                Ok(())
            }
            RowId::Resolution | RowId::RefreshRate => {
                if self.host.display().is_none() {
                    self.toast("No display is owned in this mode", 1);
                } else if id == RowId::Resolution {
                    self.open_choice(ChoiceKind::Resolution);
                } else {
                    self.open_choice(ChoiceKind::RefreshRate);
                }
                Ok(())
            }
            RowId::RestartService(name) => {
                self.init_request(InitRequest::Restart { service: name.clone() });
                self.toast(format!("Restarting {name}"), 1);
                Ok(())
            }
            RowId::Restart => {
                self.nav.dialog = Some(Dialog { kind: DialogKind::Power, focus: POWER_RESTART });
                Ok(())
            }
            RowId::Poweroff => {
                self.nav.dialog = Some(Dialog { kind: DialogKind::Power, focus: POWER_OFF });
                Ok(())
            }
        };
        if let Err(e) = res {
            self.toast(format!("Couldn't save settings: {e}"), 2);
        }
    }

    /// Updates from other processes.
    pub fn update(&mut self, u: Update) {
        // Rows above the focused one may appear or vanish (a network joins,
        // an interface gets an address): keep focus on the same item.
        let focused = self.rows.get(self.nav.settings_row).cloned().filter(|id| *id != RowId::Info);
        self.update_inner(u);
        if let Some(id) = focused {
            let (_, _, ids, _) = self.build_rows(self.nav.settings_cat);
            if let Some(i) = ids.iter().position(|x| *x == id) {
                if i != self.nav.settings_row {
                    self.nav.settings_row = i;
                    self.sync();
                }
            }
        }
    }

    fn update_inner(&mut self, u: Update) {
        match u {
            Update::Net(n) => {
                // A link became usable (address obtained): say which.
                let connected = |s: &Option<NetStatus>, name: &str| {
                    s.as_ref().is_some_and(|n| n.interfaces.iter().any(|i| i.name == name && i.state == LinkState::Connected))
                };
                if let Some(new) = &n {
                    for i in &new.interfaces {
                        if i.state == LinkState::Connected && self.net.is_some() && !connected(&self.net, &i.name) {
                            let what = match (&i.kind, new.wifi.as_ref().map(|w| &w.state)) {
                                (LinkKind::Wifi, Some(WifiState::Connected { ssid })) => ssid.clone(),
                                (LinkKind::Wifi, _) => "Wi-Fi".into(),
                                _ => "Ethernet".into(),
                            };
                            self.toast(format!("Connected to {what}"), 0);
                        }
                    }
                    // A failed attempt netd hasn't shown before.
                    if let Some(e) = new.wifi.as_ref().and_then(|w| w.last_error.as_ref()) {
                        if e.seq > self.wifi_error_seq {
                            self.wifi_error_seq = e.seq;
                            self.toast(format!("{}: {}", e.ssid, e.message), 2);
                        }
                    }
                }
                self.net = n;
            }
            Update::Bt(b) => self.bt_changed(b),
            Update::Audio(a) => self.audio_changed(a),
            Update::Services(s) => self.init_services = s,
            Update::Cec(c) => self.cec = c,
            Update::Dev(ev) => match ev {
                DevEvent::Connected { name, .. } => self.toast(format!("{name} connected"), 0),
                DevEvent::Removed { .. } => {}
                DevEvent::Volumes { volumes } => self.volumes_changed(volumes),
            },
            Update::Shell(ShellMessage::Action { action }) => return self.action(action),
            Update::Shell(ShellMessage::Toast { text }) => self.toast(text, 1),
            Update::PlayerConnected(c) => {
                self.player.connected = c;
                if !c && self.nav.screen == Screen::Player {
                    self.toast("Playback stopped: the player exited", 2);
                    self.player.state = None;
                    self.nav.leave_player();
                }
            }
            Update::Player(ev) => self.player_event(ev),
        }
        let c = self.counts();
        self.nav.clamp(&c);
        self.sync();
    }

    fn player_event(&mut self, ev: PlayerEvent) {
        match ev {
            PlayerEvent::Video { path, .. } => {
                if self.nav.screen == Screen::Player {
                    self.host.video(Some(&path));
                    self.player.video = true;
                }
            }
            PlayerEvent::Notice { message } => self.toast(message, 1),
            PlayerEvent::Stats { stats } => self.player.stats = Some(stats),
            PlayerEvent::Opened { info } => {
                if info.width > 0 {
                    self.choose_playback_mode(&info);
                }
                self.player.info = Some(info);
                // Start only after the mode switch: TVs blank while they resync.
                self.services.player(PlayerCommand::Play);
            }
            PlayerEvent::State { state } => {
                self.player.state = Some(state);
                if state == PlaybackState::Ended && self.nav.screen == Screen::Player {
                    self.stop_playback();
                }
            }
            PlayerEvent::Position { position_ms } => self.player.position_ms = position_ms,
            PlayerEvent::Error { message } => {
                self.toast(message, 2);
                if self.nav.screen == Screen::Player {
                    self.stop_playback();
                }
            }
        }
    }

    fn choose_playback_mode(&mut self, info: &MediaInfo) {
        let (Some(policy), Some(disp)) = (&self.display_policy, self.host.display()) else {
            log::info!("player: {:.3} fps content; no display owned, no mode switch", info.frame_rate());
            self.player.display_note = "None".into();
            return;
        };
        let setting = self.store.get().match_frame_rate;
        let fps = info.frame_rate();
        use tvos_display::modes::PlaybackOutput;
        match tvos_display::modes::choose_playback_output(policy, setting, &disp.offered, disp.mode, disp.vrr(), fps) {
            PlaybackOutput::Mode(mode) => match self.host.switch_mode(Some(mode)) {
                Ok(()) => {
                    log::info!("display: {fps:.3} fps content -> {}", mode.label());
                    self.mode_switched = true;
                    self.player.display_note = format!("Switched to {}", mode.rate_label());
                }
                Err(e) => {
                    log::warn!("display: mode switch failed: {e}");
                    self.player.display_note = format!("Switch to {} failed: {e}", mode.rate_label());
                }
            },
            PlaybackOutput::Vrr { refresh, repeat } => match self.host.set_vrr(true) {
                Ok(()) => {
                    log::info!(
                        "display: seamless: {fps:.3} fps content at {refresh:.3} Hz with VRR (each frame x{repeat}), mode stays {}",
                        disp.mode.label()
                    );
                    self.vrr_on = true;
                    self.player.display_note = format!("VRR · {refresh:.3} Hz · each frame ×{repeat}");
                }
                Err(e) => {
                    log::warn!("display: VRR failed, staying at {}: {e}", disp.mode.label());
                    self.player.display_note = format!("VRR failed: {e}");
                }
            },
            PlaybackOutput::Stay => {
                let why = match (setting, disp.tv_vrr, disp.vrr_capable) {
                    (tvos_settings::FrameRateMatching::SeamlessOnly, None, _) => " (seamless: the TV declares no VRR range)",
                    (tvos_settings::FrameRateMatching::SeamlessOnly, Some(_), false) => {
                        " (seamless: the GPU driver can't do VRR on this output)"
                    }
                    _ => "",
                };
                self.player.display_note = match setting {
                    tvos_settings::FrameRateMatching::Off => "None (setting Off)".into(),
                    _ => "None".into(),
                };
                log::info!(
                    "display: staying at {} for {fps:.3} fps content (setting: {}){why}",
                    disp.mode.label(),
                    setting.label()
                );
            }
        }
    }

    /// Called four times a second.
    pub fn tick(&mut self) {
        let now = Instant::now();
        // Look for devices to pair while the Bluetooth page is on screen.
        let want_scan = self.nav.screen == Screen::Settings
            && self.nav.settings_cat == CAT_REMOTES
            && self.bt.as_ref().is_some_and(|b| b.adapter.is_some());
        match (want_scan, self.bt_scan) {
            (true, None) => {
                self.bt_scan = Some(now);
                self.bt_request(BtRequest::Scan { on: true });
            }
            (true, Some(t)) if now.duration_since(t) > Duration::from_secs(60) => {
                self.bt_scan = Some(now);
                self.bt_request(BtRequest::Scan { on: true });
            }
            (false, Some(_)) => {
                self.bt_scan = None;
                self.bt_request(BtRequest::Scan { on: false });
            }
            _ => {}
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.2) {
            self.toast = None;
        }
        if self.files.loading.is_some() {
            self.files_reconcile();
        }
        if self.mode_confirm.as_ref().is_some_and(|c| now >= c.deadline) {
            self.mode_revert("no answer");
        }
        if self.revert_mode_at.is_some_and(|t| now >= t) && self.nav.screen != Screen::Player {
            self.revert_mode_at = None;
            self.mode_switched = false;
            if let Err(e) = self.host.switch_mode(None) {
                log::warn!("display: cannot return to UI mode: {e}");
            }
        }
        let saver = self.store.get().screen_saver_minutes;
        let playing = self.player.state == Some(PlaybackState::Playing);
        if saver > 0 && !self.asleep && !playing && now.duration_since(self.last_input) > Duration::from_secs(saver as u64 * 60) {
            self.sleep(false);
        }
        self.sync();
    }

    // ------------------------------------------------------------ rows ----

    fn net_rows(&self, ui: &AppWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let Some(net) = &self.net else {
            let mut r = row("Network service", "Not running");
            r.tone = 3;
            r.kind = 2;
            r.description = "netd isn't reachable, so no network is configured.".into();
            rows.push(r);
            ids.push(RowId::Info);
            return (rows, ids);
        };
        for iface in &net.interfaces {
            let kind = if iface.kind == LinkKind::Wifi { "Wi-Fi" } else { "Ethernet" };
            let (status, tone) = match iface.state {
                LinkState::Connected => (
                    format!("Connected · {}", iface.ipv4.as_ref().map(|c| c.address.as_str()).unwrap_or("")),
                    1,
                ),
                LinkState::Configuring => ("Getting an address…".into(), 0),
                LinkState::NoCarrier if iface.kind == LinkKind::Wifi => ("Not connected".into(), 0),
                LinkState::NoCarrier => ("No cable".into(), 0),
                LinkState::Disabled => ("Off".into(), 0),
                LinkState::Failed => ("No DHCP server answered".into(), 2),
            };
            let mut r = row(&format!("{kind} · {}", iface.name), status);
            r.kind = 4;
            r.tone = tone;
            r.icon = icon(if iface.kind == LinkKind::Wifi { "wifi" } else { "ethernet" }, ui);
            rows.push(r);
            ids.push(RowId::Info);
            if let Some(c) = &iface.ipv4 {
                let mut details = vec![
                    ("IP address", format!("{}/{}", c.address, c.prefix_len)),
                    ("Router", c.gateway.clone().unwrap_or_else(|| "None".into())),
                    ("DNS", if c.dns.is_empty() { "None".into() } else { c.dns.join(", ") }),
                    ("MAC address", iface.mac.clone()),
                ];
                if c.lease_secs > 0 {
                    details.push(("Lease", format!("{} min", c.lease_secs / 60)));
                }
                for (n, (label, value)) in details.drain(..).enumerate() {
                    let mut r = row(label, value);
                    r.kind = 2;
                    if n == 0 {
                        r.header = format!("{} DETAILS", kind.to_uppercase()).into();
                    }
                    rows.push(r);
                    ids.push(RowId::Info);
                }
            }
        }
        match &net.wifi {
            None => {
                let mut r = row("Wi-Fi", "No Wi-Fi adapter");
                r.kind = 2;
                r.header = "WI-FI".into();
                r.description = "This box has no Wi-Fi adapter that TV OS supports.".into();
                rows.push(r);
                ids.push(RowId::Info);
            }
            Some(w) => {
                for (n, net) in w.networks.iter().enumerate() {
                    let connecting = matches!(&w.state, WifiState::Connecting { ssid } if *ssid == net.ssid);
                    let value = if net.connected {
                        "Connected"
                    } else if connecting {
                        "Connecting…"
                    } else if net.known {
                        "Saved"
                    } else {
                        ""
                    };
                    let mut r = row(&net.ssid, value);
                    r.icon = icon("wifi", ui);
                    r.kind = 0;
                    r.tone = if net.connected { 1 } else { 0 };
                    let security = match net.security {
                        WifiSecurity::Open => "Open network (no password)",
                        WifiSecurity::Psk => "Password protected",
                        WifiSecurity::Enterprise => "Enterprise (802.1X), not supported yet",
                        WifiSecurity::Wep => "WEP, not supported",
                    };
                    r.description = format!("{security} · {}", signal_label(net.signal_dbm)).into();
                    if n == 0 {
                        r.header = "WI-FI NETWORKS".into();
                    }
                    rows.push(r);
                    ids.push(RowId::WifiNetwork(net.ssid.clone()));
                }
                let mut r = row("Search for networks", if w.scanning { "Searching…" } else { "" });
                r.kind = 3;
                r.icon = icon("search", ui);
                if w.networks.is_empty() {
                    r.header = "WI-FI NETWORKS".into();
                    r.description = "No networks in range yet.".into();
                }
                rows.push(r);
                ids.push(RowId::WifiScan);
            }
        }
        (rows, ids)
    }

    fn display_rows(&self, _ui: &AppWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let disp = self.host.display();
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let mut push = |r: SettingRow, id: RowId| {
            rows.push(r);
            ids.push(id);
        };

        let value = match (&disp, s.ui_resolution) {
            (Some(d), None) => format!("Auto · {}", d.ui_mode.size_label()),
            (Some(d), Some(_)) => d.ui_mode.size_label(),
            (None, None) => "Auto".into(),
            (None, Some((w, h))) => Mode::new(w, h, 0.0).size_label(),
        };
        let mut r = row("Resolution", value);
        r.header = "PICTURE".into();
        r.description = "What the box and its menus run at, from the resolutions your TV offers.".into();
        push(r, RowId::Resolution);

        let value = match (&disp, s.ui_refresh_hz) {
            (Some(d), None) => format!("Auto · {}", d.ui_mode.rate_label()),
            (Some(d), Some(_)) => d.ui_mode.rate_label(),
            (None, None) => "Auto".into(),
            (None, Some(hz)) => Mode::new(0, 0, hz).rate_label(),
        };
        let mut r = row("Refresh rate", value);
        r.description =
            "What the box and its menus run at. With Match content frame rate on, video switches to its own rate and comes back to this one."
                .into();
        push(r, RowId::RefreshRate);

        let hdr = self.effective_hdr();
        let mut r = row("HDR", hdr.label());
        r.description = match hdr {
            tvos_settings::HdrMode::Auto => "HDR only while HDR video plays. Menus stay SDR.",
            tvos_settings::HdrMode::Off => "Never switch the TV to HDR; HDR video is tone-mapped.",
        }
        .into();
        push(r, RowId::Hdr);

        let matching = self.effective_frame_rate_matching();
        let mut r = row("Match content frame rate", matching.label());
        let at = disp.as_ref().map(|d| d.ui_mode.rate_label()).unwrap_or_else(|| "the refresh rate above".into());
        r.description = match matching {
            tvos_settings::FrameRateMatching::Always => {
                "Switches the output to the video's frame rate, whatever it is, if the TV offers it. The screen goes black for a moment.".to_string()
            }
            tvos_settings::FrameRateMatching::SeamlessOnly => {
                "Follows the video's frame rate with variable refresh rate (VRR), without a blackout. Never switches modes."
                    .to_string()
            }
            tvos_settings::FrameRateMatching::Off => format!("Video plays at {at}, the refresh rate above."),
        }
        .into();
        push(r, RowId::FrameRate);

        if let Some(d) = &disp {
            let hdr = match (d.hdr_pq, d.hdr_hlg) {
                (true, true) => "HDR10, HLG",
                (true, false) => "HDR10",
                (false, true) => "HLG",
                _ => "SDR only",
            };
            let mut r = row("TV", d.tv_name.clone().unwrap_or_else(|| d.connector.clone()));
            r.kind = 2;
            let vrr = match (d.tv_vrr, d.vrr_capable) {
                (Some((lo, hi)), true) => format!(" · VRR {lo:.0}–{hi:.0} Hz"),
                (Some((lo, hi)), false) => format!(" · VRR {lo:.0}–{hi:.0} Hz (not usable with this GPU)"),
                (None, _) => " · no VRR".into(),
            };
            r.description = format!("{} · {} modes offered · {hdr}{vrr}", d.connector, d.offered.len()).into();
            push(r, RowId::Info);
        }

        let mut r = row(
            "Screen saver",
            if s.screen_saver_minutes == 0 { "Never".to_string() } else { format!("After {} min", s.screen_saver_minutes) },
        );
        r.header = "SCREEN".into();
        push(r, RowId::ScreenSaver);

        (rows, ids)
    }

    // ----------------------------------------------------------- sound ----

    /// The audio device whose page is open, while it is.
    fn sub_page_device(&self) -> Option<String> {
        self.nav.settings_sub.and(self.audio_page.clone()).filter(|_| self.nav.settings_cat == CAT_SOUND)
    }

    /// Every audio device the box knows: the connected ones (in use first),
    /// then the remembered ones that aren't plugged in, by name. (id, name,
    /// its output while connected).
    fn audio_device_list(&self) -> Vec<(String, String, Option<AudioOutput>)> {
        let s = self.store.get();
        let mut out: Vec<(String, String, Option<AudioOutput>)> = Vec::new();
        if let Some(a) = &self.audio {
            let mut outs = a.outputs.clone();
            outs.sort_by_key(|o| a.active.as_ref() != Some(&o.id));
            for o in outs {
                out.push((o.id.clone(), o.name.clone(), Some(o)));
            }
        }
        let mut unplugged: Vec<(String, String, Option<AudioOutput>)> = s
            .audio_devices
            .iter()
            .filter(|(id, _)| !out.iter().any(|o| &o.0 == *id))
            .map(|(id, d)| (id.clone(), d.name.clone(), None))
            .collect();
        unplugged.sort_by(|a, b| a.1.cmp(&b.1));
        out.extend(unplugged);
        out
    }

    /// Change the open device's settings.
    fn update_audio_device(&mut self, f: impl FnOnce(&mut tvos_settings::AudioDevice)) -> std::io::Result<()> {
        let Some(id) = self.audio_page.clone() else { return Ok(()) };
        self.store.update(|s| {
            let mut d = s.audio_device(&id);
            f(&mut d);
            s.audio_devices.insert(id, d);
        })
    }

    /// New audio status: remember devices seen for the first time (they
    /// keep their settings while unplugged) and say when sound moves to
    /// another device.
    fn audio_changed(&mut self, a: Option<AudioStatus>) {
        let before = self.audio.as_ref().and_then(|a| a.active.clone());
        self.audio = a;
        let Some(st) = self.audio.clone() else { return };
        let fresh: Vec<&AudioOutput> = st
            .outputs
            .iter()
            .filter(|o| self.store.get().audio_devices.get(&o.id).is_none_or(|d| d.name != o.name))
            .collect();
        if !fresh.is_empty() {
            let r = self.store.update(|s| {
                for o in fresh {
                    let d = s.new_audio_device(&o.name);
                    s.audio_devices.entry(o.id.clone()).or_insert(d).name = o.name.clone();
                }
            });
            if let Err(e) = r {
                log::warn!("couldn't remember audio devices: {e}");
            }
        }
        if before.is_some() && st.active != before {
            if let Some(o) = st.active.as_ref().and_then(|id| st.outputs.iter().find(|o| &o.id == id)) {
                self.toast(format!("Sound on {}", o.name), 0);
            }
        }
    }

    fn sound_rows(&self, ui: &AppWindow) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let list = self.audio_device_list();
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        if list.is_empty() {
            let mut r = row("No audio device", "");
            r.kind = 2;
            r.description = "Connect a TV or AV receiver over HDMI, or a USB headset or DAC. Each one keeps its own settings.".into();
            return (vec![r], vec![RowId::Info]);
        }
        let active = self.audio.as_ref().and_then(|a| a.active.clone());
        let name_of = |id: &str| list.iter().find(|d| d.0 == id).map(|d| d.1.clone());
        let value = match (&s.audio_output, &active) {
            (None, Some(a)) => format!("Auto · {}", name_of(a).unwrap_or_default()),
            (None, None) => "Auto".into(),
            (Some(p), a) if a.as_ref() == Some(p) => name_of(p).unwrap_or_default(),
            (Some(p), _) => format!("{} (not connected)", name_of(p).unwrap_or_else(|| "A device".into())),
        };
        let mut r = row("Audio output", value);
        r.description = "Where sound goes. Auto: the device plugged in last.".into();
        rows.push(r);
        ids.push(RowId::AudioOutput);
        for (i, (id, name, out)) in list.iter().enumerate() {
            let dev = s.audio_device(id);
            let status = match out {
                Some(_) if active.as_ref() == Some(id) => "In use",
                Some(_) => "Connected",
                None => "Not connected",
            };
            let mut r = row(name, status);
            if i == 0 {
                r.header = "DEVICES".into();
            }
            r.icon = icon(if id.starts_with("hdmi:") { "tv" } else { "volume" }, ui);
            let mut summary = vec![dev.surround.label().to_string()];
            // From the saved settings, so a change shows at once (audiod
            // reports it on its next scan).
            if let Some(o) = out.as_ref().filter(|_| dev.surround == SurroundMode::Auto) {
                let on: Vec<String> =
                    o.supported_passthrough.iter().filter(|f| !dev.passthrough_off.contains(f)).map(|f| format_short(f)).collect();
                if !on.is_empty() {
                    summary.push(format!("passes through {}", on.join(", ")));
                }
            }
            if dev.delay_ms != 0 {
                summary.push(format!("delay {}", delay_label(dev.delay_ms)));
            }
            r.description = summary.join(" · ").into();
            rows.push(r);
            ids.push(RowId::AudioDevice(id.clone()));
        }
        (rows, ids)
    }

    /// One device's own settings page.
    fn audio_device_rows(&self, id: &str) -> (Vec<SettingRow>, Vec<RowId>) {
        let s = self.store.get();
        let dev = s.audio_device(id);
        let out = self.audio.as_ref().and_then(|a| a.outputs.iter().find(|o| o.id == id));
        let in_use = self.audio.as_ref().is_some_and(|a| a.active.as_deref() == Some(id));
        let mut rows = Vec::new();
        let mut ids = Vec::new();

        let kind = if id.starts_with("hdmi:") {
            "HDMI"
        } else if id.starts_with("analog:") {
            "Analog"
        } else {
            "USB"
        };
        let mut r = row(
            "Connection",
            match (out, in_use) {
                (Some(_), true) => format!("{kind} · in use"),
                (Some(_), false) => format!("{kind} · connected"),
                (None, _) => "Not connected".into(),
            },
        );
        r.kind = 2;
        r.description = match out {
            Some(o) => format!("Takes up to {} channels of PCM.", o.device_max_channels),
            None => "These settings apply when it's plugged in again.".into(),
        }
        .into();
        rows.push(r);
        ids.push(RowId::Info);

        let mut r = row("Surround sound", dev.surround.label());
        r.header = "SOUND".into();
        r.description = surround_description(dev.surround).into();
        rows.push(r);
        ids.push(RowId::DeviceSurround);

        let mut r = row("Audio delay", delay_label(dev.delay_ms));
        r.description = "Lip sync for this device: sound later (+) or earlier (−) than the picture.".into();
        rows.push(r);
        ids.push(RowId::DeviceDelay);

        match out {
            Some(o) if !o.supported_passthrough.is_empty() => {
                for (i, f) in o.supported_passthrough.iter().enumerate() {
                    let mut r = row(format_name(f), "");
                    if i == 0 {
                        r.header = "PASSTHROUGH".into();
                    }
                    r.kind = 1;
                    r.on = dev.surround == SurroundMode::Auto && !dev.passthrough_off.contains(f);
                    // What on/off means is said once, by the section's first row.
                    r.description = if dev.surround != SurroundMode::Auto {
                        format!("Off while Surround sound is {}.", dev.surround.label()).into()
                    } else if i == 0 {
                        "On: sent untouched for the device to decode. Off: decoded here.".into()
                    } else {
                        "".into()
                    };
                    rows.push(r);
                    ids.push(RowId::DevicePassthrough(f.clone()));
                }
            }
            Some(_) => {
                let mut r = row("Passthrough", "None");
                r.header = "PASSTHROUGH".into();
                r.kind = 2;
                r.description = "This device decodes no compressed formats that audio-formats.toml allows: everything is decoded here.".into();
                rows.push(r);
                ids.push(RowId::Info);
            }
            None => {
                let mut r = row("Passthrough", "Shown when connected");
                r.header = "PASSTHROUGH".into();
                r.kind = 2;
                r.description = "The formats come from the device itself.".into();
                rows.push(r);
                ids.push(RowId::Info);
            }
        }

        let mut r = row("Forget this device", "");
        r.header = " ".into();
        r.kind = 3;
        r.tone = 3;
        r.description = "Removes its settings. It starts with the defaults when it's plugged in again.".into();
        rows.push(r);
        ids.push(RowId::DeviceForget);
        (rows, ids)
    }

    /// Headless renders: the player screen with its information panel, as
    /// for a 4K HDR10 film with DTS-HD on a receiver, decoded on the GPU.
    pub fn demo_player_info(&mut self) {
        self.player.now = Some(NowPlaying {
            title: "Batman".into(),
            subtitle: "MOVIES".into(),
        });
        self.player.state = Some(PlaybackState::Playing);
        self.player.position_ms = 754_000;
        self.player.info = Some(MediaInfo {
            uri: "file:///run/media/sda1/batman.mkv".into(),
            title: "Batman".into(),
            duration_ms: 10_560_000,
            width: 3840,
            height: 2160,
            frame_rate_num: 24000,
            frame_rate_den: 1001,
            dynamic_range: DynamicRange::Hdr10,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            decoder: "hevc (GPU)".into(),
        });
        self.player.display_note = "Switched to 23.976 Hz".into();
        self.player.stats = Some(PlaybackStats {
            container: "Matroska / WebM".into(),
            bitrate_kbps: Some(58_200),
            video: Some(VideoStats {
                codec: "hevc".into(),
                profile: "Main 10".into(),
                width: 3840,
                height: 2160,
                frame_rate: 23.976,
                pixel_format: "yuv420p10le".into(),
                bit_depth: 10,
                primaries: "bt2020".into(),
                transfer: "smpte2084".into(),
                range: "limited".into(),
                bitrate_kbps: None,
                gpu: true,
                gpu_driver: "Intel iHD driver for Intel(R) Gen Graphics - 26.3.5 ()".into(),
                kernel_driver: "i915".into(),
                threads: 15,
                frame_format: "p010le".into(),
                output_width: 1920,
                output_height: 1080,
                frames_decoded: 18_080,
                frames_queued: 9,
            }),
            audio: Some(AudioStats {
                codec: "dts".into(),
                profile: "DTS-HD MA".into(),
                channels: 6,
                layout: "5.1(side)".into(),
                sample_rate: 48000,
                bitrate_kbps: Some(3_018),
                output_channels: 6,
                output_rate: 48000,
                output_format: "S16".into(),
                device: Some("hw:0,3".into()),
                device_delay_ms: 182,
                lipsync_ms: 40,
                queued_ms: 1_960,
            }),
            audio_tracks: 2,
            subtitle_tracks: 3,
            clock: "sound".into(),
            position_ms: 754_000,
        });
        self.nav.open_player();
        self.nav.player_info = true;
        self.sync();
    }

    /// The information panel's lines: values only.
    fn player_info_lines(&self) -> Vec<InfoLine> {
        let mut out = Vec::new();
        let mut line = |header: &'static str, label: &'static str, value: String, warn: bool| {
            out.push(InfoLine { header, label, value, warn });
        };
        let p = &self.player;
        let Some(st) = &p.stats else {
            line("PLAYBACK", "Status", "Waiting for the player".into(), false);
            return out;
        };
        let disp = self.host.display();

        match &st.video {
            Some(v) => {
                let codec = if v.profile.is_empty() { codec_name(&v.codec) } else { format!("{} · {}", codec_name(&v.codec), v.profile) };
                line("VIDEO", "Codec", codec, false);
                line("VIDEO", "Picture", format!("{} × {} · {:.3} fps", v.width, v.height, v.frame_rate).replace(".000 fps", " fps"), false);
                let transfer = match v.transfer.as_str() {
                    "smpte2084" => "PQ",
                    "arib-std-b67" => "HLG",
                    "" => "",
                    t => t,
                };
                let mut fmt = vec![format!("{}-bit", v.bit_depth), v.pixel_format.clone()];
                if !v.primaries.is_empty() {
                    fmt.push(v.primaries.to_uppercase().replace("BT", "BT."));
                }
                if !transfer.is_empty() {
                    fmt.push(transfer.into());
                }
                if !v.range.is_empty() {
                    fmt.push(v.range.clone());
                }
                line("VIDEO", "Format", fmt.join(" · "), false);
                if let Some(k) = v.bitrate_kbps.or(st.bitrate_kbps) {
                    line("VIDEO", "Bitrate", kbps_text(k), false);
                }
                let decoder = if v.gpu {
                    let mut d = vec!["VA-API".to_string()];
                    if !v.gpu_driver.is_empty() {
                        d.push(v.gpu_driver.trim_end_matches(" ()").to_string());
                    }
                    if !v.kernel_driver.is_empty() {
                        d.push(v.kernel_driver.clone());
                    }
                    d.join(" · ")
                } else {
                    match v.threads.max(1) {
                        1 => "Software · 1 thread".to_string(),
                        n => format!("Software · {n} threads"),
                    }
                };
                line("VIDEO", "Decoder", decoder, false);
                line("VIDEO", "Conversion", format!("{} → BGRX {} × {} (CPU)", v.frame_format, v.output_width, v.output_height), false);
                if !transfer.is_empty() && transfer != "bt709" {
                    line("VIDEO", "HDR", "Shown as SDR, no tone mapping".into(), true);
                }
                match self.host.video_totals() {
                    Some(t) => {
                        line(
                            "VIDEO",
                            "Frames",
                            format!("{} shown · {} dropped · {} queued", t.shown, t.dropped, v.frames_queued),
                            t.dropped > t.shown / 100,
                        );
                        let avg = if t.shown > 0 { t.late_us_sum / t.shown / 1000 } else { 0 };
                        line("VIDEO", "Lateness", format!("{avg} ms average"), avg > 20);
                    }
                    None => line("VIDEO", "Frames", format!("{} decoded", v.frames_decoded), false),
                }
            }
            None => line("VIDEO", "Video", "None".into(), false),
        }

        if let Some(d) = &disp {
            let tv = d.tv_name.clone().unwrap_or_else(|| "Unknown".into());
            line("DISPLAY", "Output", format!("{} · {tv}", d.connector), false);
            line("DISPLAY", "Mode", d.mode.label(), false);
            if !p.display_note.is_empty() {
                line("DISPLAY", "Rate match", p.display_note.clone(), false);
            }
            let vrr = match (self.vrr_on, d.tv_vrr, d.vrr_capable) {
                (true, Some((lo, hi)), _) => format!("On · {lo:.0}–{hi:.0} Hz"),
                (true, None, _) => "On".into(),
                (false, Some((lo, hi)), true) => format!("Off · {lo:.0}–{hi:.0} Hz available"),
                (false, Some(_), false) => "Off · not supported by the GPU driver".into(),
                (false, None, _) => "Off · not supported by the TV".into(),
            };
            line("DISPLAY", "VRR", vrr, false);
            line("DISPLAY", "Signal", "SDR · 8-bit RGB".into(), false);
            let tv_hdr = match (d.hdr_pq, d.hdr_hlg) {
                (true, true) => "HDR10 · HLG",
                (true, false) => "HDR10",
                (false, true) => "HLG",
                _ => "None",
            };
            line("DISPLAY", "TV HDR", tv_hdr.into(), false);
        } else {
            line("DISPLAY", "Output", "None".into(), false);
        }

        match &st.audio {
            Some(a) => {
                let mut t = vec![codec_name(&a.codec)];
                if !a.profile.is_empty() && !codec_name(&a.codec).contains(&a.profile) {
                    t.push(a.profile.clone());
                }
                t.push(if a.layout.is_empty() { format!("{} ch", a.channels) } else { a.layout.clone() });
                t.push(rate_text(a.sample_rate));
                if let Some(k) = a.bitrate_kbps {
                    t.push(kbps_text(k));
                }
                line("AUDIO", "Track", t.join(" · "), false);
                if st.audio_tracks > 1 {
                    line("AUDIO", "Tracks", format!("1 of {}", st.audio_tracks), false);
                }
                let out = self.audio.as_ref().and_then(|s| s.outputs.iter().find(|o| o.pcm.is_some() && o.pcm == a.device));
                match (&a.device, out) {
                    (Some(dev), Some(o)) => line("AUDIO", "Device", format!("{} · {} · {dev}", o.name, kind_label(o.kind)), false),
                    (Some(dev), None) => line("AUDIO", "Device", dev.clone(), false),
                    (None, _) => line("AUDIO", "Device", "None".into(), true),
                }
                let mut dec = format!("Software → PCM {} · {} ch · {}", a.output_format, a.output_channels, rate_text(a.output_rate));
                if a.output_channels < a.channels {
                    dec.push_str(&format!(" · downmix from {} ch", a.channels));
                }
                line("AUDIO", "Decoding", dec, false);
                let pass = match (passthrough_format(&a.codec, &a.profile), out) {
                    (None, _) => "n/a",
                    (Some(_), None) => "No",
                    (Some(f), Some(o)) if o.passthrough.iter().any(|x| x == f) => "No (not implemented)",
                    (Some(f), Some(o)) if o.supported_passthrough.iter().any(|x| x == f) => "Off in device settings",
                    (Some(_), Some(_)) => "Not supported by the device",
                };
                line("AUDIO", "Passthrough", pass.into(), false);
                if a.device.is_some() {
                    line("AUDIO", "Buffer", format!("{} ms", a.device_delay_ms), false);
                    line("AUDIO", "Lip-sync", format!("{} ms", a.lipsync_ms), false);
                }
            }
            None => line("AUDIO", "Track", "None".into(), false),
        }

        line("PLAYBACK", "Clock", if st.clock == "sound" { "Audio" } else { "System" }.into(), false);
        let source = p.info.as_ref().map(|i| i.uri.trim_start_matches("file://").to_string()).unwrap_or_default();
        if !source.is_empty() {
            line("PLAYBACK", "Source", source, false);
        }
        let mut c = st.container.clone();
        if let Some(k) = st.bitrate_kbps {
            c.push_str(&format!(" · {}", kbps_text(k)));
        }
        line("PLAYBACK", "Container", c, false);
        if st.subtitle_tracks > 0 {
            line("PLAYBACK", "Subtitles", format!("{} · not shown", st.subtitle_tracks), false);
        }
        out
    }

    fn system_rows(&self) -> (Vec<SettingRow>, Vec<RowId>) {
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let mut r = row("Version", format!("TV OS {}", env!("CARGO_PKG_VERSION")));
        r.header = "ABOUT".into();
        r.kind = 2;
        rows.push(r);
        ids.push(RowId::Info);

        let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
        let kernel = if unsafe { libc::uname(&mut uts) } == 0 {
            let rel = unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) };
            format!("Linux {}", rel.to_string_lossy())
        } else {
            "Linux".into()
        };
        let mut r = row("Kernel", kernel);
        r.kind = 2;
        rows.push(r);
        ids.push(RowId::Info);

        let up = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
            .unwrap_or(0.0) as u64;
        let mut r = row("Uptime", format!("{}h {:02}m", up / 3600, (up / 60) % 60));
        r.kind = 2;
        rows.push(r);
        ids.push(RowId::Info);

        let mut r = row("HDMI-CEC", match &self.cec {
            Some(CecStatus { adapter: Some(a), physical_address, .. }) => {
                format!("{a} · {}", physical_address.clone().unwrap_or_else(|| "no address".into()))
            }
            Some(_) => "No CEC adapter".into(),
            None => "Service not running".into(),
        });
        r.kind = 2;
        rows.push(r);
        ids.push(RowId::Info);

        let s = self.store.get();
        let mut r = row("Wake switches TV input", "");
        r.kind = 1;
        r.on = s.cec_take_over_input;
        r.description = "When the box wakes, also switch the TV to this input.".into();
        rows.push(r);
        ids.push(RowId::TakeOverInput);

        match &self.init_services {
            Some(list) => {
                for (n, svc) in list.iter().enumerate() {
                    let (value, tone) = match (svc.running, svc.restarts) {
                        (true, 0) => ("Running".to_string(), 1),
                        (true, r) => (format!("Running · restarted {r}×"), 2),
                        (false, _) => ("Stopped".to_string(), 3),
                    };
                    let mut r = row(&svc.name, value);
                    r.tone = tone;
                    r.kind = 0;
                    r.description = "OK restarts this service.".into();
                    if n == 0 {
                        r.header = "SERVICES".into();
                    }
                    rows.push(r);
                    ids.push(RowId::RestartService(svc.name.clone()));
                }
            }
            None => {
                let mut r = row("Services", "init isn't reachable");
                r.header = "SERVICES".into();
                r.kind = 2;
                rows.push(r);
                ids.push(RowId::Info);
            }
        }

        let mut r = row("Restart", "");
        r.header = "POWER".into();
        r.kind = 3;
        rows.push(r);
        ids.push(RowId::Restart);
        let mut r = row("Power off", "");
        r.kind = 3;
        r.tone = 3;
        rows.push(r);
        ids.push(RowId::Poweroff);
        (rows, ids)
    }

    /// Title, rows, row actions and the empty-state text for a category.
    fn build_rows(&self, cat: usize) -> (String, Vec<SettingRow>, Vec<RowId>, String) {
        let title = match self.sub_page_device().filter(|_| cat == CAT_SOUND) {
            Some(id) => self.store.get().audio_device(&id).name,
            None => CATEGORIES[cat].0.to_string(),
        };
        let Some(ui) = self.ui.upgrade() else { return (title, vec![], vec![], String::new()) };
        let (rows, ids, empty) = match cat {
            CAT_NETWORK => {
                let (r, i) = self.net_rows(&ui);
                (r, i, "")
            }
            CAT_DISPLAY => {
                let (r, i) = self.display_rows(&ui);
                (r, i, "")
            }
            CAT_SOUND => {
                let (r, i) = match self.sub_page_device() {
                    Some(id) => self.audio_device_rows(&id),
                    None => self.sound_rows(&ui),
                };
                (r, i, "")
            }
            CAT_REMOTES => {
                let (r, i) = self.bt_rows(&ui);
                (r, i, "")
            }
            CAT_PRIVACY => (
                vec![],
                vec![],
                "TV OS has no accounts, no analytics and no telemetry. Nothing on this box sends data anywhere \
                 except the DHCP requests needed to join your network.",
            ),
            CAT_ACCESSIBILITY => {
                let mut r = row("Reduce motion", "");
                r.kind = 1;
                r.on = self.store.get().reduce_motion;
                r.description = "Crossfades only: no scaling or sliding.".into();
                (vec![r], vec![RowId::ReduceMotion], "")
            }
            CAT_DIAGNOSTICS => {
                let display = self.host.display();
                let lines = crate::diagnostics::display_lines(display.as_ref())
                    .into_iter()
                    .chain(crate::diagnostics::audio_lines(self.audio.as_ref()))
                    .chain(crate::diagnostics::bt_lines(self.bt.as_ref()));
                let rows: Vec<SettingRow> = lines
                    .map(|l| SettingRow {
                        header: l.header.into(),
                        label: l.label.into(),
                        value: l.value.into(),
                        description: l.description.into(),
                        kind: 2,
                        tone: l.tone,
                        ..Default::default()
                    })
                    .collect();
                let ids = vec![RowId::Info; rows.len()];
                (rows, ids, "")
            }
            _ => {
                let (r, i) = self.system_rows();
                (r, i, "")
            }
        };
        (title, rows, ids, empty.to_string())
    }

    fn quick_tiles(&self, ui: &AppWindow) -> Vec<QuickTileData> {
        let connected = self.net.as_ref().and_then(|n| n.interfaces.iter().find(|i| i.state == LinkState::Connected));
        let has_wifi = self.net.as_ref().is_some_and(|n| n.interfaces.iter().any(|i| i.kind == LinkKind::Wifi));
        let wifi_ssid = match self.wifi().map(|w| &w.state) {
            Some(WifiState::Connected { ssid }) => Some(ssid.clone()),
            _ => None,
        };
        let (net_label, net_value) = match connected {
            Some(i) if i.kind == LinkKind::Wifi => ("Wi-Fi", wifi_ssid.unwrap_or_else(|| i.name.clone())),
            Some(_) => ("Network", "Ethernet".to_string()),
            None if self.net.is_none() => ("Network", "Service not running".to_string()),
            None => (if has_wifi { "Wi-Fi" } else { "Network" }, "Not connected".to_string()),
        };
        let audio = self.choice_page(ChoiceKind::AudioOutput);
        let audio_value = audio.options.get(audio.current).map(|o| o.label.clone()).unwrap_or_else(|| "None".into());
        let tile = |label: &str, value: String, ic: &str, active: bool| QuickTileData {
            label: label.into(),
            value: value.into(),
            icon: icon(ic, ui),
            active,
        };
        vec![
            tile(net_label, net_value, if connected.is_some_and(|i| i.kind == LinkKind::Ethernet) { "ethernet" } else { "wifi" }, connected.is_some()),
            tile("Audio output", audio_value, "volume", false),
        ]
    }

    /// Push the whole state into the window.
    pub fn sync(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let n = &self.nav;
        ui.set_reduce_motion(self.store.get().reduce_motion);
        ui.set_screen(n.screen.index());
        ui.set_quick_open(n.quick_open);
        ui.set_dialog_open(n.dialog.is_some());
        ui.set_dialog_focus(n.dialog.map(|d| d.focus as i32).unwrap_or(0));
        if let Some(d) = n.dialog {
            let (title, body, options) = self.dialog_content(d.kind);
            ui.set_dialog_title(title.into());
            ui.set_dialog_body(body.into());
            update_model(&self.m_dialog, options);
        }

        // Clock (local time; UTC on a box without tzdata).
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&now, &mut tm) };
        const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        const MONTHS: [&str; 12] =
            ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        ui.set_clock(format!("{:02}:{:02}", tm.tm_hour, tm.tm_min).into());
        ui.set_date(format!("{} {} {}", DAYS[tm.tm_wday as usize % 7], tm.tm_mday, MONTHS[tm.tm_mon as usize % 12]).into());
        let net_connected = self.net.as_ref().and_then(|n| n.interfaces.iter().find(|i| i.state == LinkState::Connected));
        ui.set_network_icon(icon(
            match net_connected {
                Some(i) if i.kind == LinkKind::Ethernet => "ethernet",
                Some(_) => "wifi",
                None => "alert",
            },
            &ui,
        ));

        // Home
        ui.set_home_zone(n.home_zone.index());
        ui.set_home_top(n.home_top as i32);
        ui.set_home_app(n.home_app as i32);
        let entry = |a: &data::App| AppEntry {
            name: a.name.into(),
            color: data::rgb(a.color),
            icon: icon(app_icon(a.icon), &ui),
            mono: a.mono.into(),
        };
        update_model(&self.m_home_apps, data::APPS.iter().map(entry).collect());
        update_model(&self.m_all_apps, data::APPS.iter().map(entry).collect());

        // All apps
        ui.set_all_apps_focus(n.all_apps as i32);

        // Quick settings
        ui.set_quick_focus(n.quick as i32);
        let tiles = self.quick_tiles(&ui);
        update_model(&self.m_quick, tiles);
        ui.set_quick_audio_open(n.quick_audio.is_some());
        ui.set_quick_audio_focus(n.quick_audio.map(|i| i as i32).unwrap_or(-1));
        let page = self.choice_page(ChoiceKind::AudioOutput);
        let rows: Vec<ChoiceRow> = page
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| ChoiceRow {
                label: o.label.as_str().into(),
                description: o.unavailable.clone().unwrap_or_default().into(),
                available: o.unavailable.is_none(),
                selected: i == page.current,
            })
            .collect();
        update_model(&self.m_quick_audio, rows);

        // Settings
        let (title, rows, ids, empty) = self.build_rows(n.settings_cat);
        ui.set_settings_category(n.settings_cat as i32);
        ui.set_settings_in_detail(n.settings_in_detail);
        ui.set_settings_row(n.settings_row as i32);
        ui.set_detail_title(title.into());
        ui.set_detail_empty(empty.into());
        update_model(&self.m_rows, rows);
        self.rows = ids;

        // Files
        self.sync_files(&ui);

        // Keyboard screen
        self.sync_keyboard(&ui);

        // Choice screen (kept filled while it fades out)
        if let Some(kind) = self.choice.clone() {
            let page = self.choice_page(kind);
            let rows: Vec<ChoiceRow> = page
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| ChoiceRow {
                    label: o.label.as_str().into(),
                    description: o.unavailable.clone().unwrap_or_else(|| o.description.clone()).into(),
                    available: o.unavailable.is_none(),
                    selected: i == page.current,
                })
                .collect();
            // Keep the focused option in view (fixed row heights, 8px apart).
            let focus = self.nav.choice_focus.min(page.options.len().saturating_sub(1));
            let mut top = 0.0;
            let mut tops = Vec::new();
            for o in &page.options {
                tops.push(top);
                top += choice_row_height(o) + 8.0;
            }
            let content = top + 48.0;
            let bottom = tops.get(focus).copied().unwrap_or(0.0) + page.options.get(focus).map_or(0.0, choice_row_height);
            let scroll = (bottom + 120.0 - CHOICE_VIEWPORT).clamp(0.0, (content - CHOICE_VIEWPORT).max(0.0));
            ui.set_choice_title(page.title.into());
            ui.set_choice_intro(page.intro.into());
            let parent = match self.sub_page_device() {
                Some(id) => self.store.get().audio_device(&id).name,
                None => CATEGORIES[self.nav.settings_cat].0.to_string(),
            };
            ui.set_choice_parent(parent.into());
            ui.set_choice_focus(focus as i32);
            ui.set_choice_scroll(scroll);
            update_model(&self.m_choice, rows);
        }

        // Player
        let p = &self.player;
        if let Some(now) = &p.now {
            let dur = p.info.as_ref().map(|i| i.duration_ms).unwrap_or(0).max(1);
            ui.set_player_title(now.title.as_str().into());
            let fps = p
                .info
                .as_ref()
                .filter(|i| i.width > 0)
                .map(|i| format!(" · {:.3} fps", i.frame_rate()).replace(".000", ""))
                .unwrap_or_default();
            ui.set_player_subtitle(format!("{}{fps}", now.subtitle).into());
            ui.set_player_elapsed(data::fmt_duration(p.position_ms).into());
            ui.set_player_remaining(format!("-{}", data::fmt_duration(dur.saturating_sub(p.position_ms))).into());
            ui.set_player_progress((p.position_ms as f32 / dur as f32).clamp(0.0, 1.0));
        }
        ui.set_player_video(p.video && self.nav.screen == Screen::Player);
        ui.set_player_playing(p.state == Some(PlaybackState::Playing));
        let info_open = self.nav.player_info && self.nav.screen == Screen::Player;
        ui.set_player_controls(
            !info_open && (p.state != Some(PlaybackState::Playing) || p.controls_until.is_some_and(|t| Instant::now() < t)),
        );
        ui.set_player_info_open(info_open);
        ui.set_player_info_scroll(self.nav.player_info_scroll as i32);
        if info_open {
            let mut last = "";
            let rows: Vec<InfoRow> = self
                .player_info_lines()
                .into_iter()
                .map(|l| {
                    let header = if l.header != last { l.header } else { "" };
                    last = l.header;
                    InfoRow { header: header.into(), label: l.label.into(), value: l.value.into(), warn: l.warn }
                })
                .collect();
            ui.set_player_info_rows(ModelRc::new(VecModel::from(rows)));
        }

        // Notifications
        let unread = self.unread_notifications();
        ui.set_unread_notifications(if unread > 9 { "9+".into() } else if unread > 0 { unread.to_string().into() } else { "".into() });
        let rows: Vec<NotificationRow> = self
            .notifications
            .iter()
            .map(|x| NotificationRow {
                text: x.text.as_str().into(),
                time: notification_time(x.at, now).into(),
                tone: x.tone,
                unread: !x.read,
            })
            .collect();
        update_model(&self.m_notifications, rows);
        ui.set_quick_notif_focus(self.nav.quick_notif.map(|i| i as i32).unwrap_or(-1));

        // Toast
        match &self.toast {
            Some((text, tone, _)) => {
                ui.set_toast_text(text.as_str().into());
                ui.set_toast_tone(*tone);
                ui.set_toast_visible(true);
            }
            None => ui.set_toast_visible(false),
        }
        let _ = self.started;
    }
}

impl Shell {
    fn sync_files(&mut self, ui: &AppWindow) {
        let drives: Vec<NavEntry> = self
            .files
            .volumes
            .iter()
            .map(|v| NavEntry { label: files::volume_name(v).into(), icon: ui.global::<crate::Icons>().get_drive() })
            .collect();
        update_model(&self.m_drives, drives);
        ui.set_files_drive(self.nav.files_volume as i32);
        ui.set_files_in_list(self.nav.files_in_list);
        ui.set_files_row(self.nav.files_row as i32);

        let (title, info, empty) = match self.files_volume() {
            None => (
                "No drives".to_string(),
                String::new(),
                "Plug in a USB drive to see its files here. Files only shows drives you add, never the box's own storage."
                    .to_string(),
            ),
            Some(v) => {
                let empty = if let Some(reason) = files::unavailable_reason(v, &self.supported_formats) {
                    reason
                } else if let Some(e) = &self.files.error {
                    format!("This folder couldn't be read: {e}.")
                } else if let Some((_, since)) = self.files.loading {
                    // Most folders load in a few ms: only say so if it takes a while.
                    if since.elapsed() > Duration::from_millis(200) { "Loading…".into() } else { String::new() }
                } else if self.files.path.is_empty() {
                    "This drive is empty.".into()
                } else {
                    "This folder is empty.".into()
                };
                (files::volume_name(v), files::volume_info(v), empty)
            }
        };
        let n = self.files.entries.len();
        let count = match n {
            0 => String::new(),
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
        let path = if self.files.path.is_empty() {
            count
        } else if count.is_empty() {
            self.files.path.join("  ›  ")
        } else {
            format!("{}  ·  {count}", self.files.path.join("  ›  "))
        };
        ui.set_files_title(title.into());
        ui.set_files_info(info.into());
        ui.set_files_path(path.into());
        ui.set_files_empty(empty.into());

        // Only the rows near the viewport go to the UI: folders can hold
        // thousands of entries.
        let scroll = self.files_scroll();
        let first = ((scroll / FILES_PITCH) as usize).saturating_sub(1);
        let count = (FILES_VIEWPORT / FILES_PITCH).ceil() as usize + FILES_SPARE_ROWS;
        let icons = ui.global::<crate::Icons>();
        let rows: Vec<SettingRow> = self
            .files
            .entries
            .iter()
            .skip(first)
            .take(count)
            .map(|e| {
                let (icon, kind, value) = match e.kind {
                    files::Kind::Folder => (icons.get_folder(), 0, String::new()),
                    files::Kind::Video => (icons.get_film(), 2, files::fmt_size(e.size)),
                    files::Kind::Audio => (icons.get_music(), 2, files::fmt_size(e.size)),
                    files::Kind::Image => (icons.get_photos(), 2, files::fmt_size(e.size)),
                    files::Kind::Subtitle | files::Kind::Other => (icons.get_file(), 2, files::fmt_size(e.size)),
                };
                SettingRow { label: e.name.as_str().into(), value: value.into(), icon, kind, ..Default::default() }
            })
            .collect();
        update_model(&self.m_files, rows);
        ui.set_files_first(first as i32);
        ui.set_files_scroll(scroll);
    }
}

impl Shell {
    fn sync_keyboard(&mut self, ui: &AppWindow) {
        let kb = &self.keyboard;
        let rows = keyboard::rows(kb.page(), kb.shift);
        let n = kb.text.chars().count();
        let mut caps = Vec::new();
        let mut focus = 0;
        for (r, row) in rows.iter().enumerate() {
            let mut x = 0;
            for (c, &(key, w)) in row.iter().enumerate() {
                if (r, c) == self.nav.keyboard_focus {
                    focus = caps.len() as i32;
                }
                let (label, kind) = match key {
                    Key::Char(ch) => (ch.to_string(), 0),
                    Key::Shift => ("shift".into(), 1),
                    Key::Page => (if kb.symbols { "ABC" } else { "?123" }.into(), 1),
                    Key::Space => ("space".into(), 1),
                    Key::Erase => (String::new(), 3),
                    Key::Reveal => (if kb.reveal { "Hide" } else { "Show" }.into(), 1),
                    Key::Done => ("Join".into(), 2),
                };
                caps.push(KeyCap {
                    label: label.into(),
                    row: r as i32,
                    x: x as i32,
                    w: w as i32,
                    kind,
                    active: key == Key::Shift && kb.shift,
                    enabled: key != Key::Done || n >= keyboard::MIN_PASSPHRASE,
                });
                x += w as u32;
            }
        }
        update_model(&self.m_keys, caps);
        ui.set_kb_focus(focus);
        ui.set_kb_title("Wi-Fi password".into());
        ui.set_kb_subtitle(format!("for {}", kb.ssid).into());
        let shown: String = if kb.reveal { kb.text.clone() } else { "•".repeat(n) };
        ui.set_kb_text(shown.into());
        let (hint, warn) = match &kb.error {
            Some(e) => (e.clone(), true),
            None if n == 0 => (format!("At least {} characters", keyboard::MIN_PASSPHRASE), false),
            None => (format!("{n} characters"), false),
        };
        ui.set_kb_hint(hint.into());
        ui.set_kb_hint_warn(warn);
    }
}

