//! Frame cadence: how many display refreshes each video frame is shown for.
//!
//! When the display runs at an integer multiple of the content rate (24 fps
//! at 24 Hz or 48 Hz, 25 at 50) every frame is held equally long. Otherwise
//! the pattern is uneven (24 fps at 60 Hz gives 3:2 pulldown: judder), which
//! is why playback switches the display mode when the setting allows it.

#[derive(Debug, Clone, PartialEq)]
pub struct Cadence {
    /// Refresh counts for consecutive frames, one full cycle.
    pub pattern: Vec<u32>,
}

impl Cadence {
    /// Compute the cadence for `content_fps` on a `display_hz` output by
    /// assigning each vsync to the frame whose presentation time it falls in.
    pub fn compute(content_fps: f64, display_hz: f64) -> Self {
        let ratio = display_hz / content_fps;
        // Find a cycle length (in frames) after which the pattern repeats.
        let mut cycle = 1;
        while cycle < 1001 && ((ratio * cycle as f64) - (ratio * cycle as f64).round()).abs() > 1e-6
        {
            cycle += 1;
        }
        let mut pattern = Vec::with_capacity(cycle.min(16));
        let mut prev = 0u64;
        for f in 1..=cycle.min(16) {
            let edge = (ratio * f as f64 - 1e-9).ceil() as u64;
            pattern.push((edge - prev) as u32);
            prev = edge;
        }
        Self { pattern }
    }

    /// True when every frame is held for the same number of refreshes.
    pub fn is_even(&self) -> bool {
        self.pattern.windows(2).all(|w| w[0] == w[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn film_on_60_is_3_2() {
        let c = Cadence::compute(24.0, 60.0);
        assert_eq!(c.pattern, vec![3, 2]);
        assert!(!c.is_even());
    }

    #[test]
    fn matched_rates_are_even() {
        assert!(Cadence::compute(24000.0 / 1001.0, 24000.0 / 1001.0).is_even());
        assert_eq!(Cadence::compute(25.0, 50.0).pattern, vec![2]);
    }
}
