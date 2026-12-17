//! The keyboard, the dialogs and Quick settings: what opens over the other screens.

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
            DialogKind::ConfirmMode | DialogKind::SleepSoon | DialogKind::Uninstall => 2,
            DialogKind::Bridge { .. } => 3,
            DialogKind::AppOptions {
                from_home: true, ..
            } => 3,
            DialogKind::AppOptions {
                from_home: false,
                uninstall,
                ..
            } => 2 + uninstall as usize,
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
                    DialogKind::SleepSoon => vec![Effect::SleepSoon(false)],
                    DialogKind::Bridge { .. } => vec![Effect::BridgeAnswer {
                        allow: false,
                        remember: false,
                    }],
                    _ => vec![Effect::Moved],
                }
            }
            Action::Ok if d.kind == DialogKind::ConfirmMode => {
                self.dialog = None;
                vec![Effect::ConfirmMode(d.focus == CONFIRM_KEEP)]
            }
            // The checkbox: ticked or not, the dialog stays.
            Action::Ok if d.focus == BRIDGE_REMEMBER && matches!(d.kind, DialogKind::Bridge { .. }) => {
                let DialogKind::Bridge { remember } = d.kind else {
                    return vec![];
                };
                d.kind = DialogKind::Bridge {
                    remember: !remember,
                };
                self.dialog = Some(d);
                vec![Effect::Moved]
            }
            Action::Ok if matches!(d.kind, DialogKind::Bridge { .. }) => {
                self.dialog = None;
                let DialogKind::Bridge { remember } = d.kind else {
                    return vec![];
                };
                let allow = d.focus == BRIDGE_ALLOW;
                vec![Effect::BridgeAnswer {
                    allow,
                    remember: allow && remember,
                }]
            }
            Action::Ok if d.kind == DialogKind::SleepSoon => {
                self.dialog = None;
                vec![Effect::SleepSoon(d.focus == SLEEP_NOW)]
            }
            Action::Ok if d.kind == DialogKind::Uninstall => {
                self.dialog = None;
                if d.focus == UNINSTALL_YES {
                    vec![Effect::Uninstall]
                } else {
                    vec![Effect::Moved]
                }
            }
            Action::Ok if matches!(d.kind, DialogKind::AppOptions { .. }) => {
                self.dialog = None;
                let DialogKind::AppOptions {
                    from_home,
                    uninstall,
                    ..
                } = d.kind
                else {
                    return vec![];
                };
                match (from_home, d.focus) {
                    (true, 0) => {
                        self.home_moving = true;
                        vec![Effect::AppOption(AppChoice::Move)]
                    }
                    (true, 1) | (false, 0) => vec![Effect::AppOption(AppChoice::ToggleHome)],
                    (false, 1) if uninstall => vec![Effect::AppOption(AppChoice::Uninstall)],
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
        if let Some(f) = self.quick_timer {
            return match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    match step(f, c.quick_timer, d) {
                        Some(i) => {
                            self.quick_timer = Some(i);
                            vec![Effect::Moved]
                        }
                        None => vec![],
                    }
                }
                Action::Ok if f < c.quick_timer => {
                    self.quick_timer = None;
                    vec![Effect::QuickTimerChoose(f)]
                }
                Action::Back | Action::Left => {
                    self.quick_timer = None;
                    vec![Effect::Moved]
                }
                Action::Menu => {
                    self.quick_timer = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        // Over the tiles: the music that plays.
        if let Some(f) = self.quick_music {
            return match action {
                Action::Left if f > 0 => {
                    self.quick_music = Some(f - 1);
                    vec![Effect::Moved]
                }
                Action::Right if f < 2 => {
                    self.quick_music = Some(f + 1);
                    vec![Effect::Moved]
                }
                Action::Down => {
                    self.quick_music = None;
                    self.quick = QS_NETWORK;
                    vec![Effect::Moved]
                }
                Action::Ok => match f {
                    0 => {
                        self.quick_music = None;
                        self.quick_open = false;
                        vec![Effect::OpenPlayer]
                    }
                    1 => vec![Effect::PlayPause],
                    _ => vec![Effect::Skip(1)],
                },
                Action::Back | Action::Menu => {
                    self.quick_music = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        if c.music
            && action == Action::Up
            && self.quick_notif.is_none()
            && self.quick < QS_POWER_OFF
        {
            self.quick_music = Some(0);
            return vec![Effect::Moved];
        }
        // Between the tiles and the buttons: "Clear all", then the list.
        if let Some(f) = self.quick_notif {
            let n = c.notifications;
            return match action {
                Action::Up if f == 0 => {
                    self.quick_notif = None;
                    self.quick = QS_TIMER;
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
            // From the tiles of the last row (Audio has none under it).
            Action::Down if (q == QS_AUDIO || q == QS_TIMER) && into_list => {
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
            // Nothing beside the timer: Audio, above on the right.
            Action::Right if q == QS_TIMER => Some(QS_AUDIO),
            Action::Up if q >= QS_POWER_OFF => {
                Some(if q == QS_SETTINGS { QS_AUDIO } else { QS_TIMER })
            }
            Action::Up if q == QS_TIMER => Some(QS_NETWORK),
            Action::Down if q == QS_NETWORK => Some(QS_TIMER),
            Action::Down if q == QS_TIMER => Some(QS_POWER_OFF),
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
                QS_TIMER => vec![Effect::QuickTimerOpen],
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
}
