//! Night mode (decision 0057): loud passages quieter, quiet ones louder,
//! on the PCM the box decodes, before its volume. Never on a passthrough
//! burst: the receiver has its own night mode.
//!
//! A feed-forward compressor on all channels at once (the picture of the
//! sound doesn't move), then a limiter that keeps every sample under the
//! ceiling. No look-ahead: nothing is delayed, so lip sync and pause
//! (which takes back what the device hadn't played) are as without it.

/// Where compression starts (dBFS, the loudest channel).
const THRESHOLD_DB: f32 = -24.0;
/// Above it, every 3 dB in gives 1 dB out.
const RATIO: f32 = 3.0;
/// Compression comes in gradually over this many dB around the threshold.
const KNEE_DB: f32 = 8.0;
/// What quiet passages (dialogue) gain.
const MAKEUP_DB: f32 = 6.0;
/// How fast a loud sound is caught, and let go.
const ATTACK_MS: f32 = 5.0;
const RELEASE_MS: f32 = 250.0;
/// No sample goes above this (dBFS).
const CEILING_DB: f32 = -1.0;
const LIMITER_RELEASE_MS: f32 = 60.0;

/// Time constant `ms` at `rate`, as a one-pole smoothing coefficient.
fn coef(ms: f32, rate: u32) -> f32 {
    (-1.0 / (ms * 0.001 * rate.max(1) as f32)).exp()
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The gain (dB, ≤ 0) the compressor applies to a sound at `level` dBFS.
pub fn reduction_db(level: f32) -> f32 {
    let over = level - THRESHOLD_DB;
    let slope = 1.0 / RATIO - 1.0;
    if over <= -KNEE_DB / 2.0 {
        0.0
    } else if over < KNEE_DB / 2.0 {
        slope * (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
    } else {
        slope * over
    }
}

/// Night mode's state for one stream at one rate: made again when either
/// changes (a new title, a seek, another output).
pub struct Night {
    rate: u32,
    attack: f32,
    release: f32,
    limiter_release: f32,
    /// The detector's level (dBFS).
    level: f32,
    /// The limiter's gain (≤ 1).
    limit: f32,
    ceiling: f32,
    /// Dither noise when going back to 16 bits.
    seed: u32,
}

impl Night {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            attack: coef(ATTACK_MS, rate),
            release: coef(RELEASE_MS, rate),
            limiter_release: coef(LIMITER_RELEASE_MS, rate),
            level: -120.0,
            limit: 1.0,
            ceiling: lin(CEILING_DB),
            seed: 0x1234_5678,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Processes interleaved S16 or S32 samples (24 bits travel as S32) in
    /// place.
    pub fn process(&mut self, samples: &mut [u8], bits: u32, channels: usize) {
        let channels = channels.max(1);
        let size = if bits > 16 { 4 } else { 2 };
        let full = if bits > 16 { 2_147_483_648.0 } else { 32_768.0 };
        let mut frame = [0f32; 8];
        for chunk in samples.chunks_exact_mut(size * channels) {
            let n = channels.min(frame.len());
            let mut peak = 0f32;
            for (c, s) in frame.iter_mut().take(n).enumerate() {
                let b = &chunk[c * size..(c + 1) * size];
                *s = if size == 4 {
                    i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / full
                } else {
                    i16::from_le_bytes([b[0], b[1]]) as f32 / full
                };
                peak = peak.max(s.abs());
            }
            // The detector follows the loudest channel, in dB.
            let level = db(peak);
            let k = if level > self.level {
                self.attack
            } else {
                self.release
            };
            self.level = level + k * (self.level - level);
            let mut g = lin(reduction_db(self.level) + MAKEUP_DB);
            // The limiter: down at once to keep under the ceiling, back up
            // slowly.
            let out_peak = peak * g;
            let want = if out_peak > self.ceiling {
                self.ceiling / out_peak
            } else {
                1.0
            };
            self.limit = if want < self.limit {
                want
            } else {
                want + self.limiter_release * (self.limit - want)
            };
            g *= self.limit;
            for (c, s) in frame.iter().take(n).enumerate() {
                let b = &mut chunk[c * size..(c + 1) * size];
                let y = (s * g).clamp(-1.0, 1.0);
                if size == 4 {
                    let v = (y as f64 * full as f64)
                        .round()
                        .clamp(i32::MIN as f64, i32::MAX as f64);
                    b.copy_from_slice(&(v as i32).to_le_bytes());
                } else {
                    // Triangular dither, as the decoder's own conversion
                    // to 16 bits has.
                    let d = self.noise() - self.noise();
                    let v = (y * full + d)
                        .round()
                        .clamp(i16::MIN as f32, i16::MAX as f32);
                    b.copy_from_slice(&(v as i16).to_le_bytes());
                }
            }
        }
    }

    /// Uniform noise in [0, 1) (xorshift32).
    fn noise(&mut self) -> f32 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// `secs` of a 1 kHz sine at `dbfs` on `channels`, as S16 or S32.
    fn sine(dbfs: f32, secs: f32, channels: usize, bits: u32) -> Vec<u8> {
        let a = lin(dbfs);
        let n = (secs * RATE as f32) as usize;
        let mut out = Vec::new();
        for i in 0..n {
            let x = a * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin();
            for _ in 0..channels {
                if bits > 16 {
                    out.extend_from_slice(&((x * 2_147_483_647.0) as i32).to_le_bytes());
                } else {
                    out.extend_from_slice(&((x * 32_767.0) as i16).to_le_bytes());
                }
            }
        }
        out
    }

    /// The loudest sample of the last `secs`, in dBFS.
    fn peak_db(samples: &[u8], secs: f32, channels: usize, bits: u32) -> f32 {
        let size = if bits > 16 { 4 } else { 2 };
        let frames = samples.len() / (size * channels);
        let from = frames - (secs * RATE as f32) as usize;
        let full = if bits > 16 { 2_147_483_648.0 } else { 32_768.0 };
        let peak = samples[from * size * channels..]
            .chunks_exact(size)
            .map(|b| {
                if size == 4 {
                    i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / full
                } else {
                    i16::from_le_bytes([b[0], b[1]]) as f32 / full
                }
                .abs()
            })
            .fold(0f32, f32::max);
        db(peak)
    }

    #[test]
    fn the_curve() {
        assert_eq!(reduction_db(-40.0), 0.0, "quiet: untouched");
        // 12 dB over: 8 dB less (1 in for every 3).
        assert!((reduction_db(-12.0) + 8.0).abs() < 0.01);
        // In the knee: some, less than the full slope.
        let r = reduction_db(THRESHOLD_DB);
        assert!(r < 0.0 && r > -2.0, "{r}");
    }

    #[test]
    fn loud_comes_down_and_quiet_goes_up() {
        for bits in [16, 32] {
            let mut n = Night::new(RATE);
            let mut loud = sine(-3.0, 1.0, 2, bits);
            n.process(&mut loud, bits, 2);
            let out = peak_db(&loud, 0.5, 2, bits);
            assert!(
                out < -9.0,
                "{bits} bits: a -3 dBFS sound comes out at {out:.1}"
            );

            let mut n = Night::new(RATE);
            let mut quiet = sine(-40.0, 1.0, 2, bits);
            n.process(&mut quiet, bits, 2);
            let out = peak_db(&quiet, 0.5, 2, bits);
            assert!(
                (out - (-40.0 + MAKEUP_DB)).abs() < 0.5,
                "{bits} bits: {out:.1}"
            );
        }
    }

    #[test]
    fn the_range_narrows() {
        // Dialogue at -36, then an explosion at -6: 30 dB apart before,
        // far less after.
        let mut n = Night::new(RATE);
        let mut s = sine(-36.0, 2.0, 2, 16);
        n.process(&mut s, 16, 2);
        let quiet = peak_db(&s, 0.5, 2, 16);
        let mut s = sine(-6.0, 2.0, 2, 16);
        n.process(&mut s, 16, 2);
        let loud = peak_db(&s, 0.5, 2, 16);
        assert!(loud - quiet < 20.0, "{:.1} dB apart", loud - quiet);
    }

    #[test]
    fn never_above_the_ceiling() {
        // A sudden full-scale burst after silence: the detector hasn't
        // caught up, the limiter has.
        let mut n = Night::new(RATE);
        let mut s = sine(-60.0, 1.0, 6, 32);
        s.extend(sine(0.0, 0.2, 6, 32));
        n.process(&mut s, 32, 6);
        let out = peak_db(&s, 0.2, 6, 32);
        assert!(out <= CEILING_DB + 0.01, "{out:.2}");
    }

    /// What it costs: `cargo test --release -p matte-playback night_cost
    /// -- --ignored --nocapture`, on the board.
    #[test]
    #[ignore]
    fn night_cost() {
        let mut s = sine(-12.0, 10.0, 8, 32);
        let mut n = Night::new(RATE);
        let t = std::time::Instant::now();
        n.process(&mut s, 32, 8);
        let took = t.elapsed();
        println!(
            "10 s of 7.1 at 48 kHz, 32 bits: {took:?} ({:.2} % of one core)",
            took.as_secs_f64() / 10.0 * 100.0
        );
    }

    #[test]
    fn channels_move_together() {
        // Loud on the left, quiet on the right: both get the same gain.
        let mut n = Night::new(RATE);
        let (l, r) = (lin(-6.0), lin(-30.0));
        let mut s = Vec::new();
        for i in 0..RATE as usize {
            let x = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin();
            s.extend_from_slice(&((l * x * 32_767.0) as i16).to_le_bytes());
            s.extend_from_slice(&((r * x * 32_767.0) as i16).to_le_bytes());
        }
        n.process(&mut s, 16, 2);
        let tail = &s[s.len() / 2..];
        let left: Vec<u8> = tail.chunks_exact(4).flat_map(|f| [f[0], f[1]]).collect();
        let right: Vec<u8> = tail.chunks_exact(4).flat_map(|f| [f[2], f[3]]).collect();
        let gap = peak_db(&left, 0.4, 1, 16) - peak_db(&right, 0.4, 1, 16);
        assert!((gap - 24.0).abs() < 0.5, "left and right {gap:.1} dB apart");
    }
}
