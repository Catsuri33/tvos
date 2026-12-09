use std::time::{Duration, Instant};
use matte_ipc::Action;

/// Key repeat generator. Pure logic with time passed in, so it can be tested.
#[derive(Debug)]
pub struct Repeater {
    delay: Duration,
    interval: Duration,
    held: Option<(Action, Instant)>, // action and when the next repeat is due
}

impl Repeater {
    pub fn new(delay_ms: u32, rate_hz: u32) -> Self {
        Self {
            delay: Duration::from_millis(delay_ms as u64),
            interval: Duration::from_millis(1000 / rate_hz.max(1) as u64),
            held: None,
        }
    }

    /// A key went down. Starts repeating if the action repeats.
    pub fn press(&mut self, action: Action, now: Instant) {
        self.held = action.repeats().then(|| (action, now + self.delay));
    }

    /// A key went up.
    pub fn release(&mut self, action: Action) {
        if matches!(self.held, Some((a, _)) if a == action) {
            self.held = None;
        }
    }

    /// Whatever is held is let go of (its device went away, or the kernel
    /// dropped its events, the release possibly among them).
    pub fn release_all(&mut self) {
        self.held = None;
    }

    /// How long until the next repeat is due, if a key is held.
    pub fn timeout(&self, now: Instant) -> Option<Duration> {
        self.held.map(|(_, due)| due.saturating_duration_since(now))
    }

    /// Returns the action to repeat if one is due, and schedules the next.
    pub fn poll(&mut self, now: Instant) -> Option<Action> {
        let (action, due) = self.held?;
        if now < due {
            return None;
        }
        // Never queue a burst after a stall: schedule from now.
        self.held = Some((action, now + self.interval));
        Some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_after_delay_at_rate() {
        let t0 = Instant::now();
        let mut r = Repeater::new(400, 8);
        r.press(Action::Down, t0);
        assert_eq!(r.poll(t0 + Duration::from_millis(399)), None);
        assert_eq!(r.poll(t0 + Duration::from_millis(400)), Some(Action::Down));
        assert_eq!(r.poll(t0 + Duration::from_millis(450)), None);
        assert_eq!(r.poll(t0 + Duration::from_millis(525)), Some(Action::Down));
        r.release(Action::Down);
        assert_eq!(r.poll(t0 + Duration::from_secs(5)), None);
    }

    #[test]
    fn ok_does_not_repeat() {
        let t0 = Instant::now();
        let mut r = Repeater::new(400, 8);
        r.press(Action::Ok, t0);
        assert_eq!(r.timeout(t0), None);
        assert_eq!(r.poll(t0 + Duration::from_secs(1)), None);
    }

    #[test]
    fn releasing_other_key_keeps_repeat() {
        let t0 = Instant::now();
        let mut r = Repeater::new(100, 10);
        r.press(Action::Left, t0);
        r.release(Action::Right);
        assert_eq!(r.poll(t0 + Duration::from_millis(100)), Some(Action::Left));
    }
}
