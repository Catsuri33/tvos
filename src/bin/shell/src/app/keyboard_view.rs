use super::*;

/// The keyboard screen's text field (a Wi-Fi password for `ssid`).
#[derive(Debug, Default)]
pub(super) struct KeyboardView {
    pub(super) ssid: String,
    pub(super) text: String,
    pub(super) symbols: bool,
    pub(super) shift: bool,
    pub(super) reveal: bool,
    pub(super) error: Option<String>,
}

impl KeyboardView {
    pub(super) fn page(&self) -> Page {
        if self.symbols { Page::Symbols } else { Page::Letters }
    }
}

impl Shell {
    pub(super) fn sync_keyboard(&mut self, ui: &AppWindow) {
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

impl Shell {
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

    pub(super) fn keyboard_edit(&mut self, key: Key) {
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
}
