//! The app catalog: the apps built into the shell.

use slint::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Files,
    Settings,
}

pub struct App {
    pub name: &'static str,
    pub color: u32,
    pub mono: &'static str,
    pub icon: Icon,
    pub builtin: Builtin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Folder,
    Gear,
}

pub const APPS: &[App] = &[
    App { name: "Files", color: 0x4A5361, mono: "Fi", icon: Icon::Folder, builtin: Builtin::Files },
    App { name: "Settings", color: 0x3A404A, mono: "Se", icon: Icon::Gear, builtin: Builtin::Settings },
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
