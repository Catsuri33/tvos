//! Remote keys from the TV: presses, repeats and releases.
//!
//! While a key is held, the TV sends `<User Control Pressed>` again every
//! 200 to 500 ms and `<User Control Released>` when it goes up (HDMI 1.4b
//! CEC 13.13.3). A key neither repeated nor released within the Follower
//! Safety Timeout (550 ms) is taken as up.
//!
//! Some TVs never send `<User Control Released>`. Until the TV has sent one,
//! each press goes to the shell with its release at once, as before: a
//! hold would otherwise be seen on every tap. Once it has, holds and
//! repeats are told to the shell as evdev's are.

use matte_ipc::{Action, ShellMessage};
use std::time::{Duration, Instant};

/// The Follower Safety Timeout.
pub const SAFETY_TIMEOUT: Duration = Duration::from_millis(550);

#[derive(Default)]
pub struct Keys {
    /// The key down: its operand, its action, when it last came.
    held: Option<(u8, Action, Instant)>,
    /// The TV has sent a `<User Control Released>`.
    releases_seen: bool,
}

fn key(action: Action, repeat: bool, release: bool) -> ShellMessage {
    ShellMessage::Key {
        action,
        repeat,
        release,
    }
}

/// The shell only looks at OK's and Home's releases (a press or a hold),
/// as `InputEvent::release` says.
fn reports_release(action: Action) -> bool {
    matches!(action, Action::Ok | Action::Home)
}

impl Keys {
    /// `<User Control Pressed>` with `operand`, mapped to `action` (`None`:
    /// not in the keymap).
    pub fn pressed(
        &mut self,
        operand: u8,
        action: Option<Action>,
        now: Instant,
    ) -> Vec<ShellMessage> {
        let mut out = Vec::new();
        if let Some((op, held, _)) = self.held {
            if op == operand {
                // Still held: the TV repeats it.
                self.held = Some((op, held, now));
                if held.repeats() {
                    out.push(key(held, true, false));
                }
                return out;
            }
            out.extend(self.release());
        }
        let Some(action) = action else {
            return out;
        };
        out.push(key(action, false, false));
        if self.releases_seen {
            self.held = Some((operand, action, now));
        } else if reports_release(action) {
            out.push(key(action, false, true));
        }
        out
    }

    /// `<User Control Released>`.
    pub fn released(&mut self) -> Vec<ShellMessage> {
        self.releases_seen = true;
        self.release()
    }

    /// When the key held is taken as up if nothing comes.
    pub fn deadline(&self) -> Option<Instant> {
        self.held.map(|(_, _, at)| at + SAFETY_TIMEOUT)
    }

    /// The key held, if its deadline has passed.
    pub fn expire(&mut self, now: Instant) -> Vec<ShellMessage> {
        match self.deadline() {
            Some(d) if d <= now => self.release(),
            _ => Vec::new(),
        }
    }

    fn release(&mut self) -> Vec<ShellMessage> {
        match self.held.take() {
            Some((_, action, _)) if reports_release(action) => vec![key(action, false, true)],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(m: &[ShellMessage]) -> Vec<(Action, bool, bool)> {
        m.iter()
            .map(|m| match m {
                ShellMessage::Key {
                    action,
                    repeat,
                    release,
                } => (*action, *repeat, *release),
                other => panic!("not a key: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn before_any_release_a_press_is_press_and_release() {
        let mut k = Keys::default();
        let t = Instant::now();
        assert_eq!(
            keys(&k.pressed(0x09, Some(Action::Home), t)),
            [(Action::Home, false, false), (Action::Home, false, true)]
        );
        assert_eq!(k.deadline(), None);
        // A repeat of a key not held is a new press.
        assert_eq!(
            keys(&k.pressed(0x01, Some(Action::Up), t)),
            [(Action::Up, false, false)]
        );
        assert_eq!(
            keys(&k.pressed(0x01, Some(Action::Up), t)),
            [(Action::Up, false, false)]
        );
    }

    #[test]
    fn once_the_tv_reports_releases_holds_are_seen() {
        let mut k = Keys::default();
        let t = Instant::now();
        assert!(k.released().is_empty());
        assert_eq!(
            keys(&k.pressed(0x09, Some(Action::Home), t)),
            [(Action::Home, false, false)]
        );
        // Home doesn't repeat: its repeats keep it down, nothing more.
        let later = t + Duration::from_millis(400);
        assert!(k.pressed(0x09, Some(Action::Home), later).is_empty());
        assert_eq!(k.deadline(), Some(later + SAFETY_TIMEOUT));
        assert_eq!(keys(&k.released()), [(Action::Home, false, true)]);
        assert_eq!(k.deadline(), None);
    }

    #[test]
    fn directions_repeat_and_their_releases_are_not_told() {
        let mut k = Keys::default();
        let t = Instant::now();
        k.released();
        k.pressed(0x02, Some(Action::Down), t);
        assert_eq!(
            keys(&k.pressed(0x02, Some(Action::Down), t)),
            [(Action::Down, true, false)]
        );
        assert!(k.released().is_empty());
    }

    #[test]
    fn a_key_not_repeated_in_time_goes_up() {
        let mut k = Keys::default();
        let t = Instant::now();
        k.released();
        k.pressed(0x00, Some(Action::Ok), t);
        assert!(k.expire(t + Duration::from_millis(500)).is_empty());
        assert_eq!(
            keys(&k.expire(t + SAFETY_TIMEOUT)),
            [(Action::Ok, false, true)]
        );
        assert!(k.expire(t + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn another_key_releases_the_one_held() {
        let mut k = Keys::default();
        let t = Instant::now();
        k.released();
        k.pressed(0x00, Some(Action::Ok), t);
        assert_eq!(
            keys(&k.pressed(0x0d, Some(Action::Back), t)),
            [(Action::Ok, false, true), (Action::Back, false, false)]
        );
        // A key the keymap doesn't know still lets go of the one held.
        assert!(k.pressed(0x99, None, t).is_empty());
        assert_eq!(k.deadline(), None);
    }
}
