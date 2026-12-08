//! The keyboard, the search, the dialogs and Quick settings: what opens over the other screens.

use super::*;

impl Nav {
    pub(super) fn handle_keyboard(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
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

    pub(super) fn handle_dialog(&mut self, mut d: Dialog, action: Action) -> Vec<Effect> {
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

    pub(super) fn handle_quick(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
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

    /// The search: its keys on the left, the rows it found on the right.
    /// Right past the last key goes to them; Left on a row's first title,
    /// or Back, comes back to the keys.
    pub(super) fn handle_search(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        let moved = vec![Effect::Moved];
        if let Some((r, card)) = self.search_card {
            let len = c.search_rows.get(r).copied().unwrap_or(0);
            let to = match action {
                Action::Left if card == 0 => None,
                Action::Back => None,
                Action::Left => Some((r, card - 1)),
                Action::Right if card + 1 < len => Some((r, card + 1)),
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    match step(r, c.search_rows.len(), d) {
                        // The same column, as far as the row goes.
                        Some(r) => Some((r, card.min(c.search_rows[r].saturating_sub(1)))),
                        None => return vec![],
                    }
                }
                Action::Ok if card < len => return vec![Effect::SearchPick { row: r, card }],
                _ => return vec![],
            };
            self.search_card = to;
            return moved;
        }
        if c.search_keys.is_empty() {
            return vec![];
        }
        self.search_key = keyboard::clamp(&c.search_keys, self.search_key);
        let dir = match action {
            Action::Up => keyboard::Dir::Up,
            Action::Down => keyboard::Dir::Down,
            Action::Left => keyboard::Dir::Left,
            Action::Right => keyboard::Dir::Right,
            Action::Ok => return vec![Effect::SearchKey(self.search_key.0, self.search_key.1)],
            Action::Back if c.search_symbols => return vec![Effect::SearchLetters],
            Action::Back => {
                self.go_back();
                return vec![Effect::SearchClosed];
            }
            _ => return vec![],
        };
        match keyboard::step(&c.search_keys, self.search_key, dir) {
            Some(f) => {
                self.search_key = f;
                moved
            }
            None if action == Action::Right && !c.search_rows.is_empty() => {
                self.search_card = Some((0, 0));
                moved
            }
            None => vec![],
        }
    }
}
