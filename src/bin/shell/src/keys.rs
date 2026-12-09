//! Keyboard input in the desktop window and scripted actions in headless mode.

use matte_ipc::Action;

#[cfg(feature = "desktop")]
pub fn desktop_key(
    text: &str,
    repeat: bool,
    shortcuts: &matte_policy::Keymap,
) -> matte_input::InputEvent {
    use slint::platform::Key;

    let is = |k: Key| text == slint::SharedString::from(k).as_str();
    let mut chars = text.chars();
    // Slint represents navigation and other special keys in the private use area.
    let glyph = chars.next().filter(|c| {
        chars.next().is_none() && !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(c)
    });
    let erase = is(Key::Backspace);
    let submit = is(Key::Return);
    let action = if submit {
        Some(Action::Ok)
    } else if erase || is(Key::Escape) {
        Some(Action::Back)
    } else if is(Key::UpArrow) {
        Some(Action::Up)
    } else if is(Key::DownArrow) {
        Some(Action::Down)
    } else if is(Key::LeftArrow) {
        Some(Action::Left)
    } else if is(Key::RightArrow) {
        Some(Action::Right)
    } else if is(Key::Home) {
        Some(Action::Home)
    } else if is(Key::Menu) {
        Some(Action::Menu)
    } else if is(Key::PageUp) {
        Some(Action::ChannelUp)
    } else if is(Key::PageDown) {
        Some(Action::ChannelDown)
    } else {
        glyph.and_then(|ch| match ch {
            ' ' => Some(Action::PlayPause),
            '+' | '=' => Some(Action::VolumeUp),
            '-' => Some(Action::VolumeDown),
            _ => matte_input::keyboard_shortcut(ch, shortcuts),
        })
    };
    matte_input::InputEvent {
        action: action.filter(|a| !repeat || a.repeats()),
        text: glyph,
        erase,
        submit,
        repeat,
        ..Default::default()
    }
}

/// Action names used in headless scripts.
pub fn script_action(name: &str) -> Option<Action> {
    Action::from_name(name)
}

/// Secondary maps can be edited without taking down the shell.
pub fn load_optional_keymap(name: &str) -> matte_policy::Keymap {
    matte_policy::Keymap::load(name).unwrap_or_else(|e| {
        log::warn!("input: {e}; using an empty keymap");
        matte_policy::Keymap::default()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn unreadable_optional_map_leaves_an_empty_map() {
        assert_eq!(
            super::load_optional_keymap("\0"),
            matte_policy::Keymap::default()
        );
    }
}
