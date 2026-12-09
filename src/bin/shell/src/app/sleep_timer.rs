//! The sleep timer (decision 0049): the box sleeps, the TV too, after a
//! while or when what plays ends. Chosen in Quick settings; not a setting,
//! nothing is kept.
//!
//! A minute before the time, "Going to sleep in N s" asks whether to keep
//! watching. Nothing answers: it sleeps at zero.

use super::*;

/// How long before the time the viewer is asked.
const WARNING: Duration = Duration::from_secs(60);

/// The choices of the list, in minutes (0: Off); "When this ends" follows
/// while something plays.
const MINUTES: [u64; 7] = [0, 15, 30, 45, 60, 90, 120];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SleepTimer {
    /// At `deadline`, `minutes` after it was chosen.
    At { deadline: Instant, minutes: u64 },
    /// When the title playing ends; it stops otherwise: the timer is off.
    WhenEnds,
}

fn duration_label(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

impl Shell {
    /// "When this ends" can be chosen: a title plays or is paused, and it
    /// isn't live TV (it doesn't end).
    fn sleep_timer_can_wait_for_end(&self) -> bool {
        matches!(
            self.player.state,
            Some(PlaybackState::Playing | PlaybackState::Paused)
        ) && self.live.session.is_none()
    }

    /// The list's choices, and the one in effect.
    pub(super) fn sleep_timer_choices(&self) -> (Vec<String>, usize) {
        let mut labels: Vec<String> = MINUTES
            .iter()
            .map(|&m| {
                if m == 0 {
                    "Off".into()
                } else {
                    duration_label(m)
                }
            })
            .collect();
        if self.sleep_timer_can_wait_for_end() {
            labels.push("When this ends".into());
        }
        let current = match self.sleep_timer {
            None => 0,
            Some(SleepTimer::At { minutes, .. }) => {
                MINUTES.iter().position(|&m| m == minutes).unwrap_or(0)
            }
            Some(SleepTimer::WhenEnds) => MINUTES.len().min(labels.len() - 1),
        };
        (labels, current)
    }

    pub(super) fn sleep_timer_rows(&self) -> Vec<ChoiceRow> {
        let (labels, current) = self.sleep_timer_choices();
        labels
            .into_iter()
            .enumerate()
            .map(|(i, l)| ChoiceRow {
                label: l.into(),
                description: "".into(),
                available: true,
                selected: i == current,
            })
            .collect()
    }

    /// Choice `i` of the list.
    pub(super) fn set_sleep_timer(&mut self, i: usize) {
        self.sleep_timer_dialog_closed();
        self.sleep_timer = match MINUTES.get(i) {
            Some(0) => None,
            Some(&minutes) => Some(SleepTimer::At {
                deadline: Instant::now() + Duration::from_secs(minutes * 60),
                minutes,
            }),
            None if self.sleep_timer_can_wait_for_end() => Some(SleepTimer::WhenEnds),
            None => None,
        };
        let text = match self.sleep_timer {
            None => "Sleep timer off".to_string(),
            Some(SleepTimer::At { minutes, .. }) => {
                format!("Sleeping in {}", duration_label(minutes))
            }
            Some(SleepTimer::WhenEnds) => "Sleeping when this ends".to_string(),
        };
        log::info!("sleep timer: {text}");
        self.flash(text, 0);
    }

    /// The Sleep timer tile's value, and whether a timer runs.
    pub(super) fn sleep_timer_label(&self) -> (String, bool) {
        match self.sleep_timer {
            None => ("Off".into(), false),
            Some(SleepTimer::At { deadline, .. }) => {
                let left = deadline.saturating_duration_since(Instant::now());
                let minutes = left.as_secs().div_ceil(60).max(1);
                (format!("{} left", duration_label(minutes)), true)
            }
            Some(SleepTimer::WhenEnds) => ("When this ends".into(), true),
        }
    }

    fn sleep_soon_open(&self) -> bool {
        self.nav
            .dialog
            .is_some_and(|d| d.kind == DialogKind::SleepSoon)
    }

    /// The dialog goes, if it is up (the timer changed or went).
    fn sleep_timer_dialog_closed(&mut self) {
        if self.sleep_soon_open() {
            self.nav.dialog = None;
        }
    }

    /// The seconds left, for the dialog.
    pub(super) fn sleep_timer_seconds_left(&self) -> u64 {
        match self.sleep_timer {
            Some(SleepTimer::At { deadline, .. }) => {
                let left = deadline.saturating_duration_since(Instant::now());
                left.as_secs_f32().ceil() as u64
            }
            _ => 0,
        }
    }

    /// The viewer's answer to "Going to sleep in N s".
    pub(super) fn sleep_soon(&mut self, now: bool) {
        if now {
            self.apply(Effect::Sleep);
        } else {
            self.sleep_timer = None;
            log::info!("sleep timer: off, the viewer keeps watching");
            self.flash("Sleep timer off", 0);
        }
    }

    /// A title ended (the player said so): "When this ends" sleeps now.
    pub(super) fn sleep_timer_title_ended(&mut self) {
        if self.sleep_timer == Some(SleepTimer::WhenEnds) {
            log::info!("sleep timer: the title ended");
            self.apply(Effect::Sleep);
        }
    }

    /// The dialog at its minute, sleep at the time; "When this ends" goes
    /// when nothing plays any more. Whether the screen changed.
    pub(super) fn sleep_timer_tick(&mut self, now: Instant) -> bool {
        match self.sleep_timer {
            None => false,
            Some(SleepTimer::WhenEnds) => {
                // Stopped (Back, Stop, the app): there is no "this" now.
                if self.player.state.is_none() {
                    log::info!("sleep timer: playback stopped, off");
                    self.sleep_timer = None;
                    return true;
                }
                false
            }
            Some(SleepTimer::At { deadline, .. }) if now >= deadline => {
                log::info!("sleep timer: time");
                self.sleep_timer_dialog_closed();
                self.apply(Effect::Sleep);
                true
            }
            Some(SleepTimer::At { deadline, .. }) => {
                // Asked once, over whatever is on screen, but not over
                // another question (the next tick asks), nor a screen off.
                if now + WARNING >= deadline
                    && !self.asleep
                    && self.nav.dialog.is_none()
                    && !self.nav.setup
                {
                    self.nav.open_sleep_soon();
                    return true;
                }
                // The tile's minutes, while quick settings show it.
                self.nav.quick_open
            }
        }
    }

    /// When `sleep_timer_tick` has something to do next.
    pub(super) fn sleep_timer_next(&self) -> Option<Instant> {
        let now = Instant::now();
        let Some(SleepTimer::At { deadline, .. }) = self.sleep_timer else {
            return None;
        };
        let second = now + Duration::from_secs(1);
        let next = if self.sleep_soon_open() || now + WARNING >= deadline {
            // The countdown, second by second (or asking again, after
            // another dialog).
            second
        } else if self.nav.quick_open {
            // The tile's minute changing.
            let left = deadline - now;
            now + Duration::from_secs(left.as_secs() % 60 + 1)
        } else {
            deadline - WARNING
        };
        Some(next.min(deadline))
    }
}
