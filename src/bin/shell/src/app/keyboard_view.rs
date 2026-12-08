use super::*;

/// The keyboard screen's text field: what an app asked for (decision
/// 0022).
#[derive(Debug, Default)]
pub(super) struct KeyboardView {
    /// The app that asked (its run), to give the text to.
    pub(super) app: Option<u64>,
    pub(super) request: tvos_ipc::app::TextRequest,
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

/// The most a field takes when the app sets no limit.
const MAX_TEXT: usize = 256;

impl KeyboardView {
    pub(super) fn page(&self) -> Page {
        if self.symbols {
            Page::Symbols
        } else {
            Page::Letters
        }
    }

    /// The keys, as the app asked for them.
    pub(super) fn rows(&self) -> Vec<Vec<keyboard::Cap>> {
        match self.request.layout {
            tvos_ipc::app::TextLayout::Text => keyboard::rows(self.page(), self.shift),
            tvos_ipc::app::TextLayout::Address => keyboard::address_rows(self.page(), self.shift),
        }
    }

    fn max_len(&self) -> usize {
        match self.request.max_len {
            0 => MAX_TEXT,
            n => n as usize,
        }
    }

    fn min_len(&self) -> usize {
        self.request.min_len as usize
    }

    fn secret(&self) -> bool {
        self.request.secret
    }
}

/// The keys of `rows` as they are drawn, and which one has the focus.
/// `face`: a key's label and kind (`KeyCap`).
pub(super) fn key_caps(
    rows: &[Vec<keyboard::Cap>],
    focus: (usize, usize),
    face: impl Fn(Key) -> (String, i32),
) -> (Vec<KeyCap>, i32) {
    let mut caps = Vec::new();
    let mut at = 0;
    for (r, row) in rows.iter().enumerate() {
        let mut x = 0;
        for (c, &(key, w)) in row.iter().enumerate() {
            if (r, c) == focus {
                at = caps.len() as i32;
            }
            let (label, kind) = face(key);
            caps.push(KeyCap {
                label: label.into(),
                row: r as i32,
                x,
                w: w as i32,
                kind,
                active: false,
                enabled: true,
            });
            x += w as i32;
        }
    }
    (caps, at)
}

/// The face of a key that is the same on every keyboard.
pub(super) fn default_cap(key: Key) -> (String, i32) {
    match key {
        Key::Char(ch) => (ch.to_string(), 0),
        Key::Shift => ("shift".into(), 1),
        Key::Space => ("space".into(), 1),
        Key::Erase => (String::new(), 3),
        Key::Done => ("Done".into(), 2),
        Key::Page | Key::Reveal => (String::new(), 1),
    }
}

impl Shell {
    pub(super) fn sync_keyboard(&mut self, ui: &AppWindow) {
        let kb = &self.keyboard;
        let rows = kb.rows();
        let n = kb.text.chars().count();
        let password = kb.secret();
        let (mut caps, focus) = key_caps(&rows, self.nav.keyboard_focus, |key| match key {
            Key::Page => (if kb.symbols { "ABC" } else { "?123" }.into(), 1),
            // Text that isn't secret is always shown: that key clears it
            // instead.
            Key::Reveal if !password => ("Clear".into(), 1),
            Key::Reveal => (if kb.reveal { "Hide" } else { "Show" }.into(), 1),
            Key::Done if !kb.request.done_label.is_empty() => (kb.request.done_label.clone(), 2),
            key => default_cap(key),
        });
        for (cap, (key, _)) in caps.iter_mut().zip(rows.iter().flatten()) {
            cap.active = *key == Key::Shift && kb.shift;
            cap.enabled = *key != Key::Done || n >= kb.min_len();
        }
        update_model(&self.m_keys, caps);
        ui.set_kb_focus(focus);
        ui.set_kb_title(kb.request.title.as_str().into());
        ui.set_kb_subtitle(kb.request.subtitle.as_str().into());
        let shown: String = if kb.reveal || !password {
            kb.text.clone()
        } else {
            "•".repeat(n)
        };
        ui.set_kb_text(shown.into());
        let (min, max) = (kb.min_len(), kb.request.max_len as usize);
        let (hint, warn) = match &kb.error {
            Some(e) => (e.clone(), true),
            None if n == 0 && !kb.request.empty_hint.is_empty() => {
                (kb.request.empty_hint.clone(), false)
            }
            None if n == 0 && min > 0 => (format!("At least {min} characters"), false),
            None if max > 0 => (format!("{n} of {max} characters"), false),
            None => (format!("{n} characters"), false),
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
        if self.nav.screen == Screen::Search
            && self.nav.dialog.is_none()
            && !self.nav.quick_open
            && !self.asleep
            && self.search_typing(&ev)
        {
            return;
        }
        let typing = self.nav.screen == Screen::Keyboard
            && self.nav.dialog.is_none()
            && !self.nav.quick_open
            && !self.asleep;
        if typing
            && matches!(
                ev.action,
                Some(Action::Up | Action::Down | Action::Left | Action::Right)
            )
        {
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
        // OK on an app tile, and Home: a press or a hold, told apart by
        // the release.
        if ev.release {
            match ev.action {
                Some(Action::Ok) => self.ok_released(),
                Some(Action::Home) => self.home_released(),
                _ => {}
            }
            return;
        }
        if ev.action == Some(Action::Ok) && !ev.repeat && !typing && self.ok_pressed() {
            self.last_input = Instant::now();
            return;
        }
        if ev.action == Some(Action::Home) && !ev.repeat && self.home_pressed() {
            self.last_input = Instant::now();
            return;
        }
        if let Some(a) = ev.action {
            // An app hears whether the key is held.
            self.repeat = ev.repeat;
            self.action(a);
            self.repeat = false;
        }
    }

    /// Characters typed on a desktop keyboard or by a headless script.
    pub fn type_text(&mut self, text: &str) -> bool {
        if self.nav.screen == Screen::Search {
            for c in text.chars() {
                self.search_edit(Key::Char(c));
            }
            self.sync();
            return true;
        }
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
            Key::Reveal if !kb.secret() => kb.text.clear(),
            Key::Reveal => kb.reveal = !kb.reveal,
            Key::Done if kb.text.chars().count() < kb.min_len() => {
                kb.error = Some(format!("This needs at least {} characters.", kb.min_len()));
            }
            Key::Done => {
                let text = std::mem::take(&mut kb.text);
                self.nav.close_keyboard();
                self.text_entered(Some(text));
            }
        }
        let c = self.counts();
        self.nav.clamp(&c);
        self.sync();
    }
}
