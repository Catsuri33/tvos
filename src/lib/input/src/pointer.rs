//! Mice and touchpads, for the app that captures them (decision 0069).
//!
//! Every mouse and touchpad adds to one pointer: `Frames` gathers motion
//! and starts a new `Pointer` whenever the buttons change, so a click is
//! never merged away. A touchpad is read as a mouse: one finger moves,
//! two scroll, a tap clicks (two fingers: the right button), and a
//! clickpad's own click is the left button, or the right one with two
//! fingers down.

use crate::{pointer_buttons as pb, Pointer};
use std::time::{Duration, Instant};

pub(crate) const EV_REL: u16 = 0x02;
pub(crate) const REL_X: u16 = 0x00;
pub(crate) const REL_Y: u16 = 0x01;
pub(crate) const REL_HWHEEL: u16 = 0x06;
pub(crate) const REL_WHEEL: u16 = 0x08;
pub(crate) const REL_WHEEL_HI_RES: u16 = 0x0b;
pub(crate) const REL_HWHEEL_HI_RES: u16 = 0x0c;
pub(crate) const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const BTN_FORWARD: u16 = 0x115;
const BTN_BACK: u16 = 0x116;
pub(crate) const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOOL_QUINTTAP: u16 = 0x148;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;
const BTN_TOOL_TRIPLETAP: u16 = 0x14e;
const BTN_TOOL_QUADTAP: u16 = 0x14f;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;

/// A wheel notch, in the 120ths `Pointer` counts in.
pub(crate) const NOTCH: i32 = 120;

/// The `pointer_buttons` bit of a mouse button, if `code` is one.
pub(crate) fn button(code: u16) -> Option<u32> {
    Some(match code {
        BTN_LEFT => pb::LEFT,
        BTN_RIGHT => pb::RIGHT,
        BTN_MIDDLE => pb::MIDDLE,
        BTN_SIDE | BTN_BACK => pb::SIDE,
        BTN_EXTRA | BTN_FORWARD => pb::EXTRA,
        _ => return None,
    })
}

/// What the mice and touchpads did since `take`.
#[derive(Debug, Default)]
pub(crate) struct Frames {
    out: Vec<Pointer>,
    /// The buttons held now.
    buttons: u32,
}

impl Frames {
    /// Motion with the buttons held now.
    pub fn motion(&mut self, dx: i32, dy: i32, wheel: i32, hwheel: i32) {
        if (dx, dy, wheel, hwheel) == (0, 0, 0, 0) {
            return;
        }
        match self.out.last_mut() {
            Some(p) if p.buttons == self.buttons => {
                p.dx = p.dx.saturating_add(dx);
                p.dy = p.dy.saturating_add(dy);
                p.wheel = p.wheel.saturating_add(wheel);
                p.hwheel = p.hwheel.saturating_add(hwheel);
            }
            _ => self.out.push(Pointer {
                dx,
                dy,
                wheel,
                hwheel,
                buttons: self.buttons,
            }),
        }
    }

    pub fn button(&mut self, bit: u32, pressed: bool) {
        let buttons = if pressed {
            self.buttons | bit
        } else {
            self.buttons & !bit
        };
        if buttons != self.buttons {
            self.buttons = buttons;
            self.out.push(Pointer {
                buttons,
                ..Default::default()
            });
        }
    }

    pub fn pending(&self) -> bool {
        !self.out.is_empty()
    }

    pub fn take(&mut self) -> Vec<Pointer> {
        std::mem::take(&mut self.out)
    }

    /// Captured no more: nothing is held, nothing is waiting.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// A mouse's wheels: in 120ths when the kernel gives them (high-resolution
/// wheels), else in notches.
#[derive(Debug, Default)]
pub(crate) struct Mouse {
    pub hi_res_wheel: bool,
    pub hi_res_hwheel: bool,
}

impl Mouse {
    /// One relative event into `frames`.
    pub fn rel(&self, code: u16, value: i32, frames: &mut Frames) {
        match code {
            REL_X => frames.motion(value, 0, 0, 0),
            REL_Y => frames.motion(0, value, 0, 0),
            REL_WHEEL_HI_RES => frames.motion(0, 0, value, 0),
            REL_HWHEEL_HI_RES => frames.motion(0, 0, 0, value),
            REL_WHEEL if !self.hi_res_wheel => frames.motion(0, 0, value.saturating_mul(NOTCH), 0),
            REL_HWHEEL if !self.hi_res_hwheel => {
                frames.motion(0, 0, 0, value.saturating_mul(NOTCH))
            }
            _ => {}
        }
    }
}

/// Mouse counts per millimetre a finger moves.
const COUNTS_PER_MM: f32 = 12.0;
/// Wheel 120ths per millimetre two fingers move: a notch every 4 mm.
const SCROLL_PER_MM: f32 = 30.0;
/// A tap: down and up within this, moving less than `TAP_TRAVEL_MM`.
const TAP_TIME: Duration = Duration::from_millis(180);
const TAP_TRAVEL_MM: f32 = 1.5;

/// A touchpad, read from the pointer the kernel emulates from its contacts
/// (ABS_X and ABS_Y follow the first finger; BTN_TOOL_* says how many are
/// down).
#[derive(Debug)]
pub(crate) struct Touchpad {
    /// Units per millimetre on each axis.
    res: (f32, f32),
    pos: (Option<i32>, Option<i32>),
    touching: bool,
    /// BTN_TOOL_FINGER .. BTN_TOOL_QUINTTAP held.
    tools: [bool; 5],
    /// Clicks and releases of its own buttons since the last frame.
    clicks: Vec<(u16, bool)>,
    /// What the last frame saw.
    fingers: u8,
    last: Option<(i32, i32)>,
    /// Motion and scrolling not yet a whole count.
    rest: [f32; 4],
    /// The touch going on: when it started, the most fingers in it, how
    /// far they went, and whether a button was clicked in it.
    touch: Option<(Instant, u8, f32, bool)>,
    /// The button the clickpad's own click pressed.
    clicked: Option<u32>,
}

impl Touchpad {
    /// `res`: units per millimetre from the kernel (0 when it doesn't say);
    /// `range`: each axis' span, which is taken as 100 mm then.
    pub fn new(res: (i32, i32), range: (i32, i32)) -> Self {
        let per_mm = |r: i32, span: i32| {
            if r > 0 {
                r as f32
            } else {
                (span.max(100) as f32) / 100.0
            }
        };
        Self {
            res: (per_mm(res.0, range.0), per_mm(res.1, range.1)),
            pos: (None, None),
            touching: false,
            tools: [false; 5],
            clicks: Vec::new(),
            fingers: 0,
            last: None,
            rest: [0.0; 4],
            touch: None,
            clicked: None,
        }
    }

    pub fn key(&mut self, code: u16, pressed: bool) {
        match code {
            BTN_TOUCH => self.touching = pressed,
            BTN_TOOL_FINGER => self.tools[0] = pressed,
            BTN_TOOL_DOUBLETAP => self.tools[1] = pressed,
            BTN_TOOL_TRIPLETAP => self.tools[2] = pressed,
            BTN_TOOL_QUADTAP => self.tools[3] = pressed,
            BTN_TOOL_QUINTTAP => self.tools[4] = pressed,
            BTN_LEFT | BTN_RIGHT | BTN_MIDDLE => self.clicks.push((code, pressed)),
            _ => {}
        }
    }

    pub fn abs(&mut self, code: u16, value: i32) {
        match code {
            ABS_X => self.pos.0 = Some(value),
            ABS_Y => self.pos.1 = Some(value),
            _ => {}
        }
    }

    /// The end of a packet (SYN_REPORT): what it did, into `frames`.
    pub fn frame(&mut self, now: Instant, frames: &mut Frames) {
        let fingers = if self.touching {
            self.tools
                .iter()
                .rposition(|&t| t)
                .map_or(1, |i| i as u8 + 1)
        } else {
            0
        };
        if self.fingers == 0 && fingers > 0 {
            self.touch = Some((now, fingers, 0.0, false));
            self.last = None;
        }
        if fingers > 0 {
            if let Some(t) = &mut self.touch {
                t.1 = t.1.max(fingers);
            }
            let here = match self.pos {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
            };
            // A finger more or less moves the point followed: start over.
            if fingers == self.fingers {
                if let (Some(l), Some(h)) = (self.last, here) {
                    let mm = (
                        (h.0 - l.0) as f32 / self.res.0,
                        (h.1 - l.1) as f32 / self.res.1,
                    );
                    if let Some(t) = &mut self.touch {
                        t.2 += mm.0.hypot(mm.1);
                    }
                    match fingers {
                        1 => {
                            let (dx, dy) = (
                                self.whole(0, mm.0 * COUNTS_PER_MM),
                                self.whole(1, mm.1 * COUNTS_PER_MM),
                            );
                            frames.motion(dx, dy, 0, 0);
                        }
                        // The page follows the fingers: down scrolls up.
                        2 => {
                            let wheel = self.whole(2, mm.1 * SCROLL_PER_MM);
                            let hwheel = self.whole(3, -mm.0 * SCROLL_PER_MM);
                            frames.motion(0, 0, wheel, hwheel);
                        }
                        _ => {}
                    }
                }
            } else {
                self.rest = [0.0; 4];
            }
            self.last = here;
        }
        for (code, pressed) in std::mem::take(&mut self.clicks) {
            if let Some(t) = &mut self.touch {
                t.3 = true;
            }
            let bit = match code {
                // A clickpad clicks with the surface: the right button with
                // two fingers down.
                BTN_LEFT if pressed => {
                    let bit = if fingers >= 2 { pb::RIGHT } else { pb::LEFT };
                    self.clicked = Some(bit);
                    bit
                }
                BTN_LEFT => self.clicked.take().unwrap_or(pb::LEFT),
                other => button(other).unwrap_or(pb::LEFT),
            };
            frames.button(bit, pressed);
        }
        if self.fingers > 0 && fingers == 0 {
            if let Some((start, most, travel, clicked)) = self.touch.take() {
                if !clicked && now.duration_since(start) <= TAP_TIME && travel <= TAP_TRAVEL_MM {
                    let bit = match most {
                        1 => pb::LEFT,
                        2 => pb::RIGHT,
                        _ => pb::MIDDLE,
                    };
                    frames.button(bit, true);
                    frames.button(bit, false);
                }
            }
            self.rest = [0.0; 4];
        }
        self.fingers = fingers;
    }

    /// `value` and what was left over, as whole counts; the rest is kept.
    fn whole(&mut self, i: usize, value: f32) -> i32 {
        let sum = self.rest[i] + value;
        let whole = sum.trunc();
        self.rest[i] = sum - whole;
        whole as i32
    }

    /// Captured again: whatever was down is forgotten.
    pub fn reset(&mut self) {
        let (res, pos) = (self.res, self.pos);
        *self = Self {
            res,
            pos,
            ..Self::new((0, 0), (0, 0))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 units a millimetre.
    fn pad() -> Touchpad {
        Touchpad::new((10, 10), (1000, 700))
    }

    fn down(t: &mut Touchpad, fingers: u8, x: i32, y: i32, at: Instant, f: &mut Frames) {
        t.key(BTN_TOUCH, true);
        for (i, code) in [BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP, BTN_TOOL_TRIPLETAP]
            .into_iter()
            .enumerate()
        {
            t.key(code, i + 1 == fingers as usize);
        }
        t.abs(ABS_X, x);
        t.abs(ABS_Y, y);
        t.frame(at, f);
    }

    fn up(t: &mut Touchpad, at: Instant, f: &mut Frames) {
        t.key(BTN_TOUCH, false);
        for code in [BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP, BTN_TOOL_TRIPLETAP] {
            t.key(code, false);
        }
        t.frame(at, f);
    }

    #[test]
    fn one_finger_moves_at_its_resolution() {
        let (mut t, mut f, now) = (pad(), Frames::default(), Instant::now());
        down(&mut t, 1, 100, 100, now, &mut f);
        // 10 mm right, 5 mm up.
        down(&mut t, 1, 200, 50, now + Duration::from_millis(300), &mut f);
        down(&mut t, 1, 205, 50, now + Duration::from_millis(310), &mut f);
        up(&mut t, now + Duration::from_millis(320), &mut f);
        assert_eq!(
            f.take(),
            [Pointer {
                dx: 126,
                dy: -60,
                ..Default::default()
            }]
        );
    }

    #[test]
    fn a_tap_clicks_and_two_fingers_right_click() {
        let (mut t, mut f, now) = (pad(), Frames::default(), Instant::now());
        down(&mut t, 1, 100, 100, now, &mut f);
        up(&mut t, now + Duration::from_millis(100), &mut f);
        let left = Pointer {
            buttons: pb::LEFT,
            ..Default::default()
        };
        assert_eq!(f.take(), [left, Pointer::default()]);
        down(&mut t, 1, 100, 100, now, &mut f);
        down(&mut t, 2, 100, 100, now + Duration::from_millis(20), &mut f);
        up(&mut t, now + Duration::from_millis(120), &mut f);
        let right = Pointer {
            buttons: pb::RIGHT,
            ..Default::default()
        };
        assert_eq!(f.take(), [right, Pointer::default()]);
        // Held too long: no click.
        down(&mut t, 1, 100, 100, now, &mut f);
        up(&mut t, now + Duration::from_millis(400), &mut f);
        assert!(f.take().is_empty());
    }

    #[test]
    fn two_fingers_scroll_with_the_page() {
        let (mut t, mut f, now) = (pad(), Frames::default(), Instant::now());
        down(&mut t, 2, 100, 100, now, &mut f);
        // 8 mm down: two notches up.
        down(
            &mut t,
            2,
            100,
            180,
            now + Duration::from_millis(300),
            &mut f,
        );
        assert_eq!(
            f.take(),
            [Pointer {
                wheel: 2 * NOTCH,
                ..Default::default()
            }]
        );
    }

    #[test]
    fn a_clickpad_click_is_left_or_right_by_the_fingers_down() {
        let (mut t, mut f, now) = (pad(), Frames::default(), Instant::now());
        down(&mut t, 2, 100, 100, now, &mut f);
        t.key(BTN_LEFT, true);
        t.frame(now, &mut f);
        t.key(BTN_LEFT, false);
        t.frame(now, &mut f);
        up(&mut t, now + Duration::from_millis(50), &mut f);
        // A click, not a tap as well.
        let right = Pointer {
            buttons: pb::RIGHT,
            ..Default::default()
        };
        assert_eq!(f.take(), [right, Pointer::default()]);
    }

    #[test]
    fn mice_motion_merges_until_a_button_changes() {
        let mut f = Frames::default();
        let m = Mouse {
            hi_res_wheel: false,
            hi_res_hwheel: false,
        };
        m.rel(REL_X, 3, &mut f);
        m.rel(REL_Y, -2, &mut f);
        m.rel(REL_WHEEL, 1, &mut f);
        f.button(pb::LEFT, true);
        m.rel(REL_X, 1, &mut f);
        f.button(pb::LEFT, false);
        assert_eq!(
            f.take(),
            [
                Pointer {
                    dx: 3,
                    dy: -2,
                    wheel: NOTCH,
                    ..Default::default()
                },
                Pointer {
                    dx: 1,
                    buttons: pb::LEFT,
                    ..Default::default()
                },
                Pointer::default(),
            ]
        );
        // A high-resolution wheel counts its 120ths, not its notches too.
        let m = Mouse {
            hi_res_wheel: true,
            hi_res_hwheel: false,
        };
        m.rel(REL_WHEEL_HI_RES, 60, &mut f);
        m.rel(REL_WHEEL, 1, &mut f);
        assert_eq!(
            f.take(),
            [Pointer {
                wheel: 60,
                ..Default::default()
            }]
        );
        assert_eq!(button(BTN_BACK), Some(pb::SIDE));
    }
}
