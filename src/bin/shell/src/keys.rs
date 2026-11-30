//! Desktop keyboard -> remote actions (development only; the device maps
//! evdev codes through policy/keymaps/evdev.toml instead).

use slint::platform::Key;
use tvos_ipc::Action;

pub fn desktop_key(text: &str) -> Option<Action> {
    let is = |k: Key| text == slint::SharedString::from(k).as_str();
    Some(if is(Key::UpArrow) {
        Action::Up
    } else if is(Key::DownArrow) {
        Action::Down
    } else if is(Key::LeftArrow) {
        Action::Left
    } else if is(Key::RightArrow) {
        Action::Right
    } else if is(Key::Return) {
        Action::Ok
    } else if is(Key::Escape) || is(Key::Backspace) {
        Action::Back
    } else if is(Key::Home) {
        Action::Home
    } else if is(Key::Menu) {
        Action::Menu
    } else {
        match text {
            "h" => Action::Home,
            "m" => Action::Menu,
            " " => Action::PlayPause,
            "+" | "=" => Action::VolumeUp,
            "-" => Action::VolumeDown,
            "p" => Action::Power,
            "i" => Action::Info,
            "t" => Action::Tracks,
            _ => return None,
        }
    })
}

/// Action names used in headless scripts.
pub fn script_action(name: &str) -> Option<Action> {
    Action::from_name(name)
}
