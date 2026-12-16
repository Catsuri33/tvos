//! A game controller in full: every button and axis, the same on every
//! controller, for apps that play games (decision 0064).
//!
//! The buttons and axes are those of the W3C "standard gamepad", which
//! SDL, browsers and game streaming clients use too. Each controller gets a
//! [`Layout`]: which of its evdev controls is which. It comes from SDL's
//! controller database when the controller is in it (`sdl.rs`), or else
//! from the codes of the kernel's gamepad specification
//! (`Documentation/input/gamepad.rst`), which xpad, hid-playstation,
//! hid-nintendo, hid-steam and xone follow.

use std::collections::HashMap;

/// A controller's button, by position: South is the bottom face button
/// (A on Xbox, Cross on PlayStation, B on Nintendo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadButton {
    South = 0,
    East = 1,
    West = 2,
    North = 3,
    LeftShoulder = 4,
    RightShoulder = 5,
    LeftTrigger = 6,
    RightTrigger = 7,
    /// View, Share, Create, Minus.
    Back = 8,
    /// Menu, Options, Plus.
    Start = 9,
    LeftStick = 10,
    RightStick = 11,
    DpadUp = 12,
    DpadDown = 13,
    DpadLeft = 14,
    DpadRight = 15,
    /// Xbox, PS, Steam, Home.
    Guide = 16,
}

impl PadButton {
    pub const ALL: [PadButton; 17] = [
        PadButton::South,
        PadButton::East,
        PadButton::West,
        PadButton::North,
        PadButton::LeftShoulder,
        PadButton::RightShoulder,
        PadButton::LeftTrigger,
        PadButton::RightTrigger,
        PadButton::Back,
        PadButton::Start,
        PadButton::LeftStick,
        PadButton::RightStick,
        PadButton::DpadUp,
        PadButton::DpadDown,
        PadButton::DpadLeft,
        PadButton::DpadRight,
        PadButton::Guide,
    ];

    /// Its bit in [`PadState::buttons`].
    pub fn bit(self) -> u32 {
        1 << self as u8
    }
}

/// A controller's axis. Sticks go from -32768 to 32767, right and down
/// positive; triggers from 0 (released) to 32767.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PadAxis {
    LeftX = 0,
    LeftY = 1,
    RightX = 2,
    RightY = 3,
    LeftTrigger = 4,
    RightTrigger = 5,
}

impl PadAxis {
    fn is_trigger(self) -> bool {
        matches!(self, PadAxis::LeftTrigger | PadAxis::RightTrigger)
    }
}

/// Everything a controller holds at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadState {
    /// One bit per [`PadButton`].
    pub buttons: u32,
    /// Indexed by [`PadAxis`].
    pub axes: [i16; 6],
}

impl PadState {
    pub fn pressed(&self, button: PadButton) -> bool {
        self.buttons & button.bit() != 0
    }

    pub fn axis(&self, axis: PadAxis) -> i16 {
        self.axes[axis as usize]
    }
}

/// Which part of an axis counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Full,
    /// From the centre to the maximum.
    Positive,
    /// From the centre to the minimum.
    Negative,
}

/// One evdev control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    Key(u16),
    Abs {
        code: u16,
        part: Part,
        invert: bool,
    },
    /// A hat axis pushed one way (-1 or 1).
    Hat {
        code: u16,
        dir: i8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Output {
    Button(PadButton),
    Axis(PadAxis, Part),
}

/// Which of a controller's controls is which button or axis.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    pub(crate) bindings: Vec<(Input, Output)>,
}

pub(crate) const BTN_SOUTH: u16 = 0x130;
pub(crate) const BTN_EAST: u16 = 0x131;
pub(crate) const BTN_NORTH: u16 = 0x133;
pub(crate) const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
pub(crate) const ABS_X: u16 = 0x00;
pub(crate) const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
pub(crate) const ABS_HAT0X: u16 = 0x10;
pub(crate) const ABS_HAT0Y: u16 = 0x11;
pub(crate) const ABS_HAT3Y: u16 = 0x17;

/// Drivers that name X and Y by their letter, not their place: their X
/// (west) is BTN_X, which is BTN_NORTH's code.
const LETTER_DRIVERS: [&str; 2] = ["xpad", "xone-gip-gamepad"];

/// What a controller has: its keys and its axes' ranges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Capabilities {
    pub keys: Vec<u16>,
    /// Code, minimum, maximum.
    pub axes: Vec<(u16, i32, i32)>,
}

impl Capabilities {
    fn has_key(&self, code: u16) -> bool {
        self.keys.contains(&code)
    }

    fn has_axis(&self, code: u16) -> bool {
        self.axes.iter().any(|a| a.0 == code)
    }
}

impl Layout {
    /// From the kernel's gamepad codes, for a controller SDL's database
    /// doesn't know. `driver` is the kernel driver bound to it.
    pub fn standard(caps: &Capabilities, driver: Option<&str>) -> Layout {
        let letters = driver.is_some_and(|d| LETTER_DRIVERS.contains(&d));
        let (west, north) = if letters {
            (BTN_NORTH, BTN_WEST)
        } else {
            (BTN_WEST, BTN_NORTH)
        };
        let keys = [
            (BTN_SOUTH, PadButton::South),
            (BTN_EAST, PadButton::East),
            (west, PadButton::West),
            (north, PadButton::North),
            (BTN_TL, PadButton::LeftShoulder),
            (BTN_TR, PadButton::RightShoulder),
            (BTN_TL2, PadButton::LeftTrigger),
            (BTN_TR2, PadButton::RightTrigger),
            (BTN_SELECT, PadButton::Back),
            (BTN_START, PadButton::Start),
            (BTN_MODE, PadButton::Guide),
            (BTN_THUMBL, PadButton::LeftStick),
            (BTN_THUMBR, PadButton::RightStick),
            (BTN_DPAD_UP, PadButton::DpadUp),
            (BTN_DPAD_DOWN, PadButton::DpadDown),
            (BTN_DPAD_LEFT, PadButton::DpadLeft),
            (BTN_DPAD_RIGHT, PadButton::DpadRight),
        ];
        let mut bindings: Vec<_> = keys
            .into_iter()
            .filter(|(code, _)| caps.has_key(*code))
            .map(|(code, b)| (Input::Key(code), Output::Button(b)))
            .collect();
        if !caps.has_key(BTN_SOUTH) {
            // A generic joystick (BTN_TRIGGER, BTN_THUMB...): its buttons
            // are only numbered. Guess the usual order of such pads.
            let numbered = [
                PadButton::South,
                PadButton::East,
                PadButton::West,
                PadButton::North,
                PadButton::LeftShoulder,
                PadButton::RightShoulder,
                PadButton::LeftTrigger,
                PadButton::RightTrigger,
                PadButton::Back,
                PadButton::Start,
                PadButton::LeftStick,
                PadButton::RightStick,
            ];
            bindings.extend(
                crate::sdl::button_codes(caps)
                    .into_iter()
                    .zip(numbered)
                    .map(|(code, b)| (Input::Key(code), Output::Button(b))),
            );
        }
        let axes = [
            (ABS_X, PadAxis::LeftX),
            (ABS_Y, PadAxis::LeftY),
            (ABS_RX, PadAxis::RightX),
            (ABS_RY, PadAxis::RightY),
            (ABS_Z, PadAxis::LeftTrigger),
            (ABS_RZ, PadAxis::RightTrigger),
        ];
        let full = |code| Input::Abs {
            code,
            part: Part::Full,
            invert: false,
        };
        bindings.extend(
            axes.into_iter()
                .filter(|(code, _)| caps.has_axis(*code))
                .map(|(code, a)| (full(code), Output::Axis(a, Part::Full))),
        );
        if caps.has_axis(ABS_HAT0X) {
            bindings.push((hat(ABS_HAT0X, -1), Output::Button(PadButton::DpadLeft)));
            bindings.push((hat(ABS_HAT0X, 1), Output::Button(PadButton::DpadRight)));
        }
        if caps.has_axis(ABS_HAT0Y) {
            bindings.push((hat(ABS_HAT0Y, -1), Output::Button(PadButton::DpadUp)));
            bindings.push((hat(ABS_HAT0Y, 1), Output::Button(PadButton::DpadDown)));
        }
        Layout { bindings }
    }
}

pub(crate) fn hat(code: u16, dir: i8) -> Input {
    Input::Hat { code, dir }
}

/// A controller's controls as they are now, and what they amount to.
#[derive(Debug, Clone)]
pub(crate) struct PadInputs {
    layout: Layout,
    ranges: HashMap<u16, (i32, i32)>,
    keys: Vec<u16>,
    abs: HashMap<u16, i32>,
    /// The last state computed.
    pub(crate) state: PadState,
}

impl PadInputs {
    /// `values` are the axes' positions when the controller was opened.
    pub(crate) fn new(layout: Layout, caps: &Capabilities, values: HashMap<u16, i32>) -> Self {
        let mut pad = PadInputs {
            layout,
            ranges: caps
                .axes
                .iter()
                .map(|&(c, min, max)| (c, (min, max)))
                .collect(),
            keys: Vec::new(),
            abs: values,
            state: PadState::default(),
        };
        pad.state = pad.compute();
        pad
    }

    pub(crate) fn key(&mut self, code: u16, pressed: bool) {
        self.keys.retain(|&k| k != code);
        if pressed {
            self.keys.push(code);
        }
    }

    /// The axes the controller has.
    pub(crate) fn axes(&self) -> Vec<u16> {
        self.ranges.keys().copied().collect()
    }

    pub(crate) fn abs(&mut self, code: u16, value: i32) {
        self.abs.insert(code, value);
    }

    /// Everything released and centred (the kernel dropped events).
    pub(crate) fn reset(&mut self) {
        self.keys.clear();
        self.abs.clear();
    }

    /// Work the state out again (at the end of each evdev packet). True if
    /// it changed.
    pub(crate) fn update(&mut self) -> bool {
        let new = self.compute();
        std::mem::replace(&mut self.state, new) != new
    }

    /// From 0 to 1: how far a control is pushed. A full axis gives its
    /// position from minimum to maximum. An axis not reported yet rests at
    /// its centre, or at its minimum if it drives a trigger.
    fn level(&self, input: Input, trigger: bool) -> f32 {
        match input {
            Input::Key(code) => f32::from(u8::from(self.keys.contains(&code))),
            Input::Hat { code, dir } => {
                let v = self.abs.get(&code).copied().unwrap_or(0);
                f32::from(u8::from(v.signum() == i32::from(dir)))
            }
            Input::Abs { code, part, invert } => {
                let Some(&(min, max)) = self.ranges.get(&code) else {
                    return 0.0;
                };
                let centre = (i64::from(min) + i64::from(max)) as f32 / 2.0;
                let rest = if trigger { min as f32 } else { centre };
                let v = self.abs.get(&code).map_or(rest, |&v| v as f32);
                let mut f = ((v - min as f32) / (max as f32 - min as f32)).clamp(0.0, 1.0);
                if invert {
                    f = 1.0 - f;
                }
                match part {
                    Part::Full => f,
                    Part::Positive => (2.0 * f - 1.0).max(0.0),
                    Part::Negative => (1.0 - 2.0 * f).max(0.0),
                }
            }
        }
    }

    fn compute(&self) -> PadState {
        let mut state = PadState::default();
        // An axis two controls drive (+leftx and -leftx) takes the larger.
        let mut axes = [0f32; 6];
        for &(input, output) in &self.layout.bindings {
            let trigger = matches!(output, Output::Axis(a, _) if a.is_trigger());
            let level = self.level(input, trigger);
            let full_axis = matches!(
                input,
                Input::Abs {
                    part: Part::Full,
                    ..
                }
            );
            match output {
                Output::Button(b) => {
                    // A whole axis counts past three quarters (a stick at
                    // rest is halfway), anything else past half.
                    let pressed = if full_axis { level > 0.75 } else { level > 0.5 };
                    if pressed {
                        state.buttons |= b.bit();
                    }
                }
                Output::Axis(a, part) => {
                    let v = match (part, a.is_trigger(), full_axis) {
                        // A stick from a whole axis: -1..1.
                        (Part::Full, false, true) => 2.0 * level - 1.0,
                        (Part::Negative, ..) => -level,
                        _ => level,
                    };
                    let slot = &mut axes[a as usize];
                    if v.abs() > slot.abs() {
                        *slot = v;
                    }
                }
            }
        }
        for (i, v) in axes.into_iter().enumerate() {
            state.axes[i] = if v < 0.0 {
                (v * 32768.0).round().max(-32768.0) as i16
            } else {
                (v * 32767.0).round().min(32767.0) as i16
            };
        }
        // Triggers are both a button and an axis on every controller: give
        // each from the other when only one is there.
        let half = i16::MAX / 2;
        for (button, axis) in [
            (PadButton::LeftTrigger, PadAxis::LeftTrigger),
            (PadButton::RightTrigger, PadAxis::RightTrigger),
        ] {
            let has_axis = self
                .layout
                .bindings
                .iter()
                .any(|(_, o)| matches!(o, Output::Axis(a, _) if *a == axis));
            if has_axis {
                if state.axis(axis) > half {
                    state.buttons |= button.bit();
                }
            } else if state.pressed(button) {
                state.axes[axis as usize] = i16::MAX;
            }
        }
        state
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A DualSense as hid-playstation shows it.
    pub(crate) fn dualsense() -> Capabilities {
        Capabilities {
            keys: vec![
                BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR, BTN_TL2, BTN_TR2,
                BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL, BTN_THUMBR,
            ],
            axes: vec![
                (ABS_X, 0, 255),
                (ABS_Y, 0, 255),
                (ABS_Z, 0, 255),
                (ABS_RX, 0, 255),
                (ABS_RY, 0, 255),
                (ABS_RZ, 0, 255),
                (ABS_HAT0X, -1, 1),
                (ABS_HAT0Y, -1, 1),
            ],
        }
    }

    fn centred() -> HashMap<u16, i32> {
        [
            (ABS_X, 128),
            (ABS_Y, 128),
            (ABS_RX, 128),
            (ABS_RY, 128),
            (ABS_Z, 0),
            (ABS_RZ, 0),
        ]
        .into()
    }

    #[test]
    fn a_dualsense_is_read_whole() {
        let caps = dualsense();
        let mut pad = PadInputs::new(
            Layout::standard(&caps, Some("playstation")),
            &caps,
            centred(),
        );
        assert_eq!(pad.state.buttons, 0);
        assert!(
            pad.state.axes.iter().all(|a| a.abs() <= 128),
            "{:?}",
            pad.state
        );

        pad.key(BTN_WEST, true); // Square
        pad.abs(ABS_RX, 255);
        pad.abs(ABS_RY, 0);
        pad.abs(ABS_Z, 255);
        pad.abs(ABS_HAT0Y, -1);
        assert!(pad.update());
        let s = pad.state;
        assert!(s.pressed(PadButton::West));
        assert!(s.pressed(PadButton::DpadUp));
        assert!(
            s.pressed(PadButton::LeftTrigger),
            "the trigger's axis presses its button"
        );
        assert!(!s.pressed(PadButton::North));
        assert_eq!(s.axis(PadAxis::RightX), 32767);
        assert_eq!(s.axis(PadAxis::RightY), -32768);
        assert_eq!(s.axis(PadAxis::LeftTrigger), 32767);
        assert_eq!(s.axis(PadAxis::RightTrigger), 0);
        assert!(!pad.update(), "nothing moved since");

        pad.reset();
        pad.update();
        assert_eq!(pad.state.buttons, 0);
    }

    #[test]
    fn xpad_names_x_and_y_by_their_letter() {
        let caps = Capabilities {
            keys: vec![BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST],
            axes: vec![],
        };
        let mut pad = PadInputs::new(Layout::standard(&caps, Some("xpad")), &caps, HashMap::new());
        pad.key(BTN_NORTH, true); // BTN_X: the X button, on the left
        pad.update();
        assert!(pad.state.pressed(PadButton::West));
    }

    #[test]
    fn a_digital_trigger_gives_its_axis() {
        let caps = Capabilities {
            keys: vec![BTN_SOUTH, BTN_TL2],
            axes: vec![],
        };
        let mut pad = PadInputs::new(Layout::standard(&caps, None), &caps, HashMap::new());
        pad.key(BTN_TL2, true);
        pad.update();
        assert_eq!(pad.state.axis(PadAxis::LeftTrigger), i16::MAX);
    }

    #[test]
    fn a_generic_joysticks_buttons_are_guessed_in_order() {
        let caps = Capabilities {
            keys: (0x120..0x12c).collect(), // BTN_TRIGGER .. BTN_BASE6
            axes: vec![(ABS_X, 0, 255), (ABS_Y, 0, 255)],
        };
        let mut pad = PadInputs::new(Layout::standard(&caps, None), &caps, HashMap::new());
        pad.key(0x121, true);
        pad.key(0x129, true);
        pad.update();
        assert!(pad.state.pressed(PadButton::East));
        assert!(pad.state.pressed(PadButton::Start));
        assert_eq!(
            pad.state.axis(PadAxis::LeftX),
            0,
            "an axis never reported is centred"
        );
    }
}
