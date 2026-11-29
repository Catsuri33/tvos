//! App catalog and media library.
//!
//! This build has no app runtime and no media scanner yet, so both lists are
//! fixed here. Apps marked `Builtin::None` are shown (they are part of the
//! launcher design) but opening them says they are not in this build.

use slint::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// Opens the player.
    Player,
    /// Opens Settings.
    Settings,
    /// Opens Files.
    Files,
    None,
}

pub struct App {
    pub name: &'static str,
    pub color: u32,
    pub mono: &'static str,
    pub icon: Icon,
    pub builtin: Builtin,
    pub on_home: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Tv,
    Music,
    Photos,
    Globe,
    Film,
    Bag,
    Folder,
    None,
}

pub const APPS: &[App] = &[
    App { name: "Video", color: 0x2B5FD9, mono: "Vi", icon: Icon::Play, builtin: Builtin::Player, on_home: true },
    App { name: "Live TV", color: 0xC2410C, mono: "TV", icon: Icon::Tv, builtin: Builtin::None, on_home: true },
    App { name: "Music", color: 0x0B7A5E, mono: "Mu", icon: Icon::Music, builtin: Builtin::None, on_home: true },
    App { name: "Photos", color: 0x7B3FC4, mono: "Ph", icon: Icon::Photos, builtin: Builtin::None, on_home: true },
    App { name: "Browser", color: 0x2A6F97, mono: "Br", icon: Icon::Globe, builtin: Builtin::None, on_home: true },
    App { name: "Media player", color: 0xA8234F, mono: "Mp", icon: Icon::Film, builtin: Builtin::Player, on_home: true },
    App { name: "App store", color: 0x2A2F37, mono: "St", icon: Icon::Bag, builtin: Builtin::None, on_home: true },
    App { name: "Files", color: 0x4A5361, mono: "Fi", icon: Icon::Folder, builtin: Builtin::Files, on_home: false },
    App { name: "Radio", color: 0x8C5A12, mono: "Ra", icon: Icon::None, builtin: Builtin::None, on_home: false },
    App { name: "Podcasts", color: 0x5B3FA0, mono: "Po", icon: Icon::None, builtin: Builtin::None, on_home: false },
    App { name: "Weather", color: 0x1F6E8C, mono: "We", icon: Icon::None, builtin: Builtin::None, on_home: false },
    App { name: "Cast receiver", color: 0x3D4451, mono: "Ca", icon: Icon::None, builtin: Builtin::None, on_home: false },
    App { name: "Settings", color: 0x3A404A, mono: "Se", icon: Icon::None, builtin: Builtin::Settings, on_home: false },
    App { name: "Games", color: 0x336B3A, mono: "Ga", icon: Icon::None, builtin: Builtin::None, on_home: false },
];

pub struct MediaItem {
    pub title: &'static str,
    pub episode: &'static str,
    pub source: &'static str,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub color: u32,
    pub art: u32,
    pub art_kind: i32,
    /// Exact frame rate, for the display-mode decision.
    pub fps_num: u32,
    pub fps_den: u32,
    pub uri: &'static str,
}

/// Demo library ("Continue watching"). Replaced by the media index once the
/// scanner exists; kept tiny so it is obviously sample data.
pub const LIBRARY: &[MediaItem] = &[
    MediaItem {
        title: "The Long Field",
        episode: "Season 1 · Episode 5",
        source: "Video",
        duration_ms: 84 * 60_000,
        position_ms: 52 * 60_000,
        color: 0x16263A,
        art: 0x2A5072,
        art_kind: 0,
        fps_num: 24000,
        fps_den: 1001,
        uri: "demo://the-long-field/s01e05",
    },
    MediaItem {
        title: "Copper Coast",
        episode: "Documentary",
        source: "Media player",
        duration_ms: 95 * 60_000,
        position_ms: 38 * 60_000,
        color: 0x3B2A1E,
        art: 0x8A5A34,
        art_kind: 1,
        fps_num: 25,
        fps_den: 1,
        uri: "demo://copper-coast",
    },
    MediaItem {
        title: "Night Shift",
        episode: "S2 · E4",
        source: "Video",
        duration_ms: 48 * 60_000,
        position_ms: 36 * 60_000,
        color: 0x1E3A33,
        art: 0x2D5A4E,
        art_kind: 2,
        fps_num: 24000,
        fps_den: 1001,
        uri: "demo://night-shift/s02e04",
    },
    MediaItem {
        title: "Orbit",
        episode: "Concert film",
        source: "Media player",
        duration_ms: 110 * 60_000,
        position_ms: 22 * 60_000,
        color: 0x2A2240,
        art: 0x4E3F7A,
        art_kind: 3,
        fps_num: 60000,
        fps_den: 1001,
        uri: "demo://orbit",
    },
    MediaItem {
        title: "Red Line",
        episode: "S1 · E1",
        source: "Video",
        duration_ms: 52 * 60_000,
        position_ms: 29 * 60_000,
        color: 0x3A1E26,
        art: 0x6B2E3E,
        art_kind: 4,
        fps_num: 30000,
        fps_den: 1001,
        uri: "demo://red-line/s01e01",
    },
];

pub fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub fn fmt_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn minutes_left(item: &MediaItem, position_ms: u64) -> String {
    let left = item.duration_ms.saturating_sub(position_ms) / 60_000;
    format!("{left} min left")
}
