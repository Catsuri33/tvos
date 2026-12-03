use super::*;

/// What the keyboard screen's text is for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum KeyboardFor {
    /// The password of Wi-Fi network `ssid`.
    WifiPassword { ssid: String },
    /// A name for audio device `id` (empty: its own name again), shown
    /// instead of `reported`, the one it gives itself.
    AudioName { id: String, reported: String },
}

impl Default for KeyboardFor {
    fn default() -> Self {
        KeyboardFor::WifiPassword { ssid: String::new() }
    }
}

/// Longest name a user can give a device.
pub(super) const MAX_NAME: usize = 40;

/// The keyboard screen's text field.
#[derive(Debug, Default)]
pub(super) struct KeyboardView {
    pub(super) purpose: KeyboardFor,
    pub(super) text: String,
    pub(super) symbols: bool,
    pub(super) shift: bool,
    pub(super) reveal: bool,
    pub(super) error: Option<String>,
    /// The last key was typed straight into the field on a real keyboard,
    /// not a move across the on-screen keys: Enter then submits the text
    /// instead of pressing the focused key.
    pub(super) typed: bool,
}

impl KeyboardView {
    pub(super) fn page(&self) -> Page {
        if self.symbols { Page::Symbols } else { Page::Letters }
    }

    fn max_len(&self) -> usize {
        match self.purpose {
            KeyboardFor::WifiPassword { .. } => keyboard::MAX_PASSPHRASE,
            KeyboardFor::AudioName { .. } => MAX_NAME,
        }
    }
}

impl Shell {
    pub(super) fn sync_keyboard(&mut self, ui: &AppWindow) {
        let kb = &self.keyboard;
        let rows = keyboard::rows(kb.page(), kb.shift);
        let n = kb.text.chars().count();
        let password = matches!(kb.purpose, KeyboardFor::WifiPassword { .. });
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
                    // A name is always shown: that key clears it instead.
                    Key::Reveal if !password => ("Clear".into(), 1),
                    Key::Reveal => (if kb.reveal { "Hide" } else { "Show" }.into(), 1),
                    Key::Done => (if password { "Join" } else { "Save" }.into(), 2),
                };
                caps.push(KeyCap {
                    label: label.into(),
                    row: r as i32,
                    x: x as i32,
                    w: w as i32,
                    kind,
                    active: key == Key::Shift && kb.shift,
                    enabled: key != Key::Done || !password || n >= keyboard::MIN_PASSPHRASE,
                });
                x += w as u32;
            }
        }
        update_model(&self.m_keys, caps);
        ui.set_kb_focus(focus);
        let (title, subtitle) = match &kb.purpose {
            KeyboardFor::WifiPassword { ssid } => ("Wi-Fi password".to_string(), format!("for {ssid}")),
            KeyboardFor::AudioName { reported, .. } => ("Name".to_string(), format!("for {reported}")),
        };
        ui.set_kb_title(title.into());
        ui.set_kb_subtitle(subtitle.into());
        let shown: String = if kb.reveal || !password { kb.text.clone() } else { "•".repeat(n) };
        ui.set_kb_text(shown.into());
        let (hint, warn) = match (&kb.error, &kb.purpose) {
            (Some(e), _) => (e.clone(), true),
            (None, KeyboardFor::AudioName { reported, .. }) if n == 0 => (format!("Empty: called {reported} again"), false),
            (None, KeyboardFor::AudioName { .. }) => (format!("{n} of {MAX_NAME} characters"), false),
            (None, _) if n == 0 => (format!("At least {} characters", keyboard::MIN_PASSPHRASE), false),
            (None, _) => (format!("{n} characters"), false),
        };
        ui.set_kb_hint(hint.into());
        ui.set_kb_hint_warn(warn);
    }
}

impl Shell {
    // -------------------------------------------------------- keyboard ----

    pub fn keyboard_layout(&self) -> KeyboardLayout {
        self.store.get().keyboard_layout
    }

    /// A key event from a device backend: on the keyboard screen, keys that
    /// type characters type them; everything else is a remote action. Enter
    /// submits text typed on a real keyboard, but after the arrows have moved
    /// across the on-screen keys it is OK and presses the focused key.
    pub fn input(&mut self, ev: tvos_input::InputEvent) {
        let typing =
            self.nav.screen == Screen::Keyboard && self.nav.dialog.is_none() && !self.nav.quick_open && !self.asleep;
        if typing && matches!(ev.action, Some(Action::Up | Action::Down | Action::Left | Action::Right)) {
            // Arrows move across the on-screen keys: Enter presses the focused one.
            self.keyboard.typed = false;
        }
        if typing && !ev.repeat {
            if ev.erase {
                return self.keyboard_edit(Key::Erase);
            }
            if ev.submit && self.keyboard.typed {
                return self.keyboard_edit(Key::Done);
            }
            if let Some(c) = ev.text {
                self.keyboard.typed = true;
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

    pub(super) fn keyboard_edit(&mut self, key: Key) {
        self.last_input = Instant::now();
        let kb = &mut self.keyboard;
        kb.error = None;
        let full = kb.text.chars().count() >= kb.max_len();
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
            Key::Reveal if matches!(kb.purpose, KeyboardFor::AudioName { .. }) => kb.text.clear(),
            Key::Reveal => kb.reveal = !kb.reveal,
            Key::Done if matches!(kb.purpose, KeyboardFor::AudioName { .. }) => {
                let KeyboardFor::AudioName { id, reported } = kb.purpose.clone() else { unreachable!() };
                let name = kb.text.trim().to_string();
                self.keyboard = KeyboardView::default();
                self.nav.close_keyboard();
                // Its own name typed again is no name of the user's.
                let given = (!name.is_empty() && name != reported).then_some(name);
                let r = self.store.update(|s| {
                    let mut d = s.audio_device(&id);
                    if d.name.is_empty() {
                        d.name = reported.clone();
                    }
                    d.display_name = given;
                    s.audio_devices.insert(id.clone(), d);
                });
                if let Err(e) = r {
                    self.save_failed(e);
                }
            }
            Key::Done => {
                if kb.text.chars().count() < keyboard::MIN_PASSPHRASE {
                    kb.error = Some(format!("Wi-Fi passwords have at least {} characters.", keyboard::MIN_PASSPHRASE));
                } else {
                    let KeyboardFor::WifiPassword { ssid } = kb.purpose.clone() else { unreachable!() };
                    let passphrase = std::mem::take(&mut kb.text);
                    self.keyboard = KeyboardView::default();
                    self.nav.close_keyboard();
                    self.net_request(NetRequest::WifiConnect { ssid: ssid.clone(), passphrase: Some(passphrase) });
                    self.flash(format!("Connecting to {ssid}…"), 1);
                }
            }
        }
        let c = self.counts();
        self.nav.clamp(&c);
        self.sync();
    }
}
