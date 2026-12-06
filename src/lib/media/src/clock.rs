use std::time::{Duration, Instant};

/// Playback clock. Media time advances with wall time while playing.
///
/// With bitstream passthrough the audio device is the master clock and this
/// clock is slaved to it via [`Clock::correct`]; with PCM output we may
/// instead resample audio slightly to follow the display (display-resample).
#[derive(Debug, Clone)]
pub struct Clock {
    base_media: Duration,
    base_wall: Option<Instant>, // Some while playing
}

impl Clock {
    pub fn new() -> Self {
        Self {
            base_media: Duration::ZERO,
            base_wall: None,
        }
    }

    pub fn now(&self, wall: Instant) -> Duration {
        match self.base_wall {
            Some(t) => self.base_media + wall.saturating_duration_since(t),
            None => self.base_media,
        }
    }

    pub fn playing(&self) -> bool {
        self.base_wall.is_some()
    }

    pub fn play(&mut self, wall: Instant) {
        if self.base_wall.is_none() {
            self.base_wall = Some(wall);
        }
    }

    pub fn pause(&mut self, wall: Instant) {
        self.base_media = self.now(wall);
        self.base_wall = None;
    }

    pub fn seek(&mut self, to: Duration, wall: Instant) {
        self.base_media = to;
        if self.base_wall.is_some() {
            self.base_wall = Some(wall);
        }
    }

    /// Nudge the clock toward an external reference (audio device position).
    /// Corrections are spread out: at most `max_step` per call, so video
    /// pacing never jumps visibly.
    pub fn correct(&mut self, reference: Duration, wall: Instant, max_step: Duration) {
        let cur = self.now(wall);
        let target = if reference > cur {
            cur + (reference - cur).min(max_step)
        } else {
            cur - (cur - reference).min(max_step)
        };
        self.seek(target, wall);
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_pause_seek() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        assert_eq!(c.now(t0 + Duration::from_secs(5)), Duration::ZERO);
        c.play(t0);
        assert_eq!(c.now(t0 + Duration::from_secs(2)), Duration::from_secs(2));
        c.pause(t0 + Duration::from_secs(2));
        assert_eq!(c.now(t0 + Duration::from_secs(10)), Duration::from_secs(2));
        c.seek(Duration::from_secs(60), t0 + Duration::from_secs(10));
        c.play(t0 + Duration::from_secs(10));
        assert_eq!(c.now(t0 + Duration::from_secs(11)), Duration::from_secs(61));
    }

    #[test]
    fn corrections_are_bounded() {
        let t0 = Instant::now();
        let mut c = Clock::new();
        c.play(t0);
        c.correct(Duration::from_millis(500), t0, Duration::from_millis(5));
        assert_eq!(c.now(t0), Duration::from_millis(5));
    }
}
