//! What the TV and the GPU allow, in words: why HDR or a frame rate
//! matching option can't work on this output. The shell (playback) and
//! Settings ask the same questions.

use crate::modes::{self, Mode};
use matte_policy::DisplayPolicy;
use matte_settings::{FrameRateMatching, HdrMode};

/// The output, as far as these questions go.
#[derive(Debug, Clone, Copy)]
pub struct Caps<'a> {
    pub offered: &'a [Mode],
    pub ui_mode: Mode,
    pub hdr_pq: bool,
    pub hdr_hlg: bool,
    /// The driver can send HDR metadata to the TV.
    pub hdr_metadata: bool,
    pub driver: &'a str,
    /// The connector's `max bpc` value and the most the driver allows.
    pub max_bpc: Option<(u64, u64)>,
    /// VRR range the TV declares, (min, max) Hz.
    pub tv_vrr: Option<(f64, f64)>,
    pub vrr_capable: bool,
}

/// Why HDR "Auto" can't work on this TV, if it can't.
pub fn hdr_unavailable(d: &Caps) -> Option<String> {
    if !d.hdr_pq && !d.hdr_hlg {
        return Some("Your TV doesn't accept HDR: it reports neither HDR10 nor HLG.".into());
    }
    if !d.hdr_metadata {
        return Some(format!(
            "Your TV accepts HDR, but the GPU driver ({}) can't send HDR on this output.",
            d.driver
        ));
    }
    if d.max_bpc.is_none_or(|(_, max)| max < 10) {
        return Some("Your TV accepts HDR, but this output can't send 10 bits per colour.".into());
    }
    None
}

/// Why a frame-rate matching option can't work with this TV and GPU
/// (`None` for the output: no display owned).
pub fn frame_rate_unavailable(
    d: Option<&Caps>,
    policy: Option<&DisplayPolicy>,
    m: FrameRateMatching,
) -> Option<String> {
    match m {
        FrameRateMatching::Always => {
            let d = d?;
            let choices = modes::rates_at(d.offered, d.ui_mode.size());
            (choices.len() <= 1).then(|| {
                format!(
                    "Your TV offers only {} at {}, so there is no other rate to switch to.",
                    d.ui_mode.rate_label(),
                    d.ui_mode.size_label()
                )
            })
        }
        FrameRateMatching::SeamlessOnly => {
            if !policy.is_some_and(|p| p.refresh_matching.vrr) {
                return Some("Turned off for this box in display-modes.toml.".into());
            }
            let Some(d) = d else {
                return Some("No display is owned in this mode.".into());
            };
            match (d.tv_vrr, d.vrr_capable) {
                (Some(_), true) => None,
                (None, _) => Some("Your TV doesn't report variable refresh rate (VRR).".into()),
                (Some((lo, hi)), _) => {
                    Some(format!("Your TV supports VRR ({lo:.0}–{hi:.0} Hz), but the GPU driver can't drive it on this output."))
                }
            }
        }
        FrameRateMatching::Off => None,
    }
}

/// The matching setting as it applies here: a saved option that can't
/// work with this TV and GPU behaves, and shows, as Off. It stays saved
/// for when the box is back on a TV and GPU where it works.
pub fn effective_frame_rate_matching(
    d: Option<&Caps>,
    policy: Option<&DisplayPolicy>,
    m: FrameRateMatching,
) -> FrameRateMatching {
    if frame_rate_unavailable(d, policy, m).is_some() {
        FrameRateMatching::Off
    } else {
        m
    }
}

/// HDR as it applies here: Auto on a TV without HDR is Off.
pub fn effective_hdr(d: Option<&Caps>, h: HdrMode) -> HdrMode {
    match (h, d) {
        (HdrMode::Auto, Some(d)) if hdr_unavailable(d).is_some() => HdrMode::Off,
        (h, _) => h,
    }
}
