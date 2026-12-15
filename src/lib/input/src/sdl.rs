//! SDL's game controller database (`policy/gamepads/gamecontrollerdb.txt`,
//! from github.com/mdqinc/SDL_GameControllerDB): which control of a
//! controller is which, for those whose driver doesn't follow the kernel's
//! gamepad codes (generic USB pads, Xbox controllers over Bluetooth, old
//! drivers). Only the Linux entries are shipped.
//!
//! An entry is "GUID,name,a:b0,leftx:a0,dpup:h0.1,...,platform:Linux,".
//! Its button, axis and hat numbers count the controller's evdev codes the
//! way SDL's Linux backend does: keys from BTN_JOYSTICK up, then those
//! below; axes in code order, hats left out; hats in pairs.

use crate::pad::{hat, Capabilities, Input, Layout, Output, PadAxis, PadButton, Part};
use crate::pad::{ABS_HAT0X, ABS_HAT3Y};
use std::collections::HashMap;
use std::path::Path;

const BTN_JOYSTICK: u16 = 0x120;
const KEY_MAX: u16 = 0x2ff;
const ABS_MAX: u16 = 0x3f;

/// The controllers SDL's database knows, by bus, vendor, product and
/// version (`struct input_id`).
#[derive(Debug, Default)]
pub struct GamepadDb {
    mappings: HashMap<[u16; 4], String>,
}

impl GamepadDb {
    /// The shipped database, or an empty one if it's missing.
    pub fn load() -> GamepadDb {
        let path = matte_policy::policy_dir().join("gamepads/gamecontrollerdb.txt");
        Self::load_from(&path).unwrap_or_else(|e| {
            log::warn!("input: no controller database ({}: {e})", path.display());
            GamepadDb::default()
        })
    }

    pub fn load_from(path: &Path) -> std::io::Result<GamepadDb> {
        Ok(Self::parse(&std::fs::read_to_string(path)?))
    }

    pub fn parse(text: &str) -> GamepadDb {
        let mut mappings = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') || !line.contains("platform:Linux") {
                continue;
            }
            let mut fields = line.splitn(3, ',');
            let (Some(guid), Some(_name), Some(mapping)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if let Some(id) = parse_guid(guid) {
                mappings.insert(id, mapping.to_string());
            }
        }
        GamepadDb { mappings }
    }

    pub fn len(&self) -> usize {
        self.mappings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mappings.is_empty()
    }

    /// The controller's layout, if the database has it: for this version,
    /// or for any version (an entry with version 0), as SDL looks.
    pub fn layout(&self, id: [u16; 4], caps: &Capabilities) -> Option<Layout> {
        let mapping = self
            .mappings
            .get(&id)
            .or_else(|| self.mappings.get(&[id[0], id[1], id[2], 0]))?;
        Some(layout(mapping, caps))
    }
}

/// bus, vendor, product, version from a GUID made of them. Others (made
/// from a name, with a name's CRC, or from another SDL driver) can't match
/// an evdev node.
fn parse_guid(guid: &str) -> Option<[u16; 4]> {
    if guid.len() != 32 {
        return None;
    }
    let b: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(guid.get(2 * i..2 * i + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let unused = [2, 3, 6, 7, 10, 11, 14, 15];
    if unused.iter().any(|&i| b[i] != 0) {
        return None;
    }
    Some([word(0), word(4), word(8), word(12)])
}

/// The key codes SDL numbers b0, b1...
pub(crate) fn button_codes(caps: &Capabilities) -> Vec<u16> {
    let mut keys = caps.keys.clone();
    keys.sort_unstable();
    keys.dedup();
    let (low, high): (Vec<u16>, Vec<u16>) = keys
        .into_iter()
        .filter(|&k| k < KEY_MAX)
        .partition(|&k| k < BTN_JOYSTICK);
    high.into_iter().chain(low).collect()
}

/// The axis codes SDL numbers a0, a1...
fn axis_codes(caps: &Capabilities) -> Vec<u16> {
    let mut axes: Vec<u16> = caps
        .axes
        .iter()
        .map(|a| a.0)
        .filter(|&c| c < ABS_MAX && !(ABS_HAT0X..=ABS_HAT3Y).contains(&c))
        .collect();
    axes.sort_unstable();
    axes
}

/// The first hat axis (HATnX) of each hat SDL numbers h0, h1...
fn hat_codes(caps: &Capabilities) -> Vec<u16> {
    (ABS_HAT0X..=ABS_HAT3Y)
        .step_by(2)
        .filter(|&x| caps.axes.iter().any(|a| a.0 == x || a.0 == x + 1))
        .collect()
}

fn output(name: &str) -> Option<Output> {
    let button = |b| Some(Output::Button(b));
    let axis = |a| Some(Output::Axis(a, Part::Full));
    match name {
        "a" => button(PadButton::South),
        "b" => button(PadButton::East),
        "x" => button(PadButton::West),
        "y" => button(PadButton::North),
        "back" => button(PadButton::Back),
        "guide" => button(PadButton::Guide),
        "start" => button(PadButton::Start),
        "leftstick" => button(PadButton::LeftStick),
        "rightstick" => button(PadButton::RightStick),
        "leftshoulder" => button(PadButton::LeftShoulder),
        "rightshoulder" => button(PadButton::RightShoulder),
        "dpup" => button(PadButton::DpadUp),
        "dpdown" => button(PadButton::DpadDown),
        "dpleft" => button(PadButton::DpadLeft),
        "dpright" => button(PadButton::DpadRight),
        "leftx" => axis(PadAxis::LeftX),
        "lefty" => axis(PadAxis::LeftY),
        "rightx" => axis(PadAxis::RightX),
        "righty" => axis(PadAxis::RightY),
        "lefttrigger" => axis(PadAxis::LeftTrigger),
        "righttrigger" => axis(PadAxis::RightTrigger),
        // misc1, paddles, touchpad: not in the standard gamepad.
        _ => None,
    }
}

/// One control: "b3", "a2", "+a2", "-a1", "a3~", "h0.4".
fn input(text: &str, buttons: &[u16], axes: &[u16], hats: &[u16]) -> Option<Input> {
    let (part, text) = match text.as_bytes().first()? {
        b'+' => (Part::Positive, &text[1..]),
        b'-' => (Part::Negative, &text[1..]),
        _ => (Part::Full, text),
    };
    let (text, invert) = match text.strip_suffix('~') {
        Some(t) => (t, true),
        None => (text, false),
    };
    let index = |s: &str| s.parse::<usize>().ok();
    match text.split_at(1) {
        ("b", n) => buttons.get(index(n)?).map(|&c| Input::Key(c)),
        ("a", n) => axes
            .get(index(n)?)
            .map(|&code| Input::Abs { code, part, invert }),
        ("h", n) => {
            let (h, mask) = n.split_once('.')?;
            let x = *hats.get(index(h)?)?;
            match mask {
                "1" => Some(hat(x + 1, -1)),
                "2" => Some(hat(x, 1)),
                "4" => Some(hat(x + 1, 1)),
                "8" => Some(hat(x, -1)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// An entry's mapping, for a controller with these controls. A number the
/// controller doesn't have is left out.
fn layout(mapping: &str, caps: &Capabilities) -> Layout {
    let (buttons, axes, hats) = (button_codes(caps), axis_codes(caps), hat_codes(caps));
    let mut bindings = Vec::new();
    for field in mapping.split(',') {
        let Some((name, value)) = field.split_once(':') else {
            continue;
        };
        let (part, name) = match name.as_bytes().first() {
            Some(b'+') => (Part::Positive, &name[1..]),
            Some(b'-') => (Part::Negative, &name[1..]),
            _ => (Part::Full, name),
        };
        let Some(mut out) = output(name) else {
            continue;
        };
        if let Output::Axis(_, p) = &mut out {
            *p = part;
        }
        if let Some(input) = input(value, &buttons, &axes, &hats) {
            bindings.push((input, out));
        }
    }
    Layout { bindings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{PadInputs, ABS_X, ABS_Y};

    const DRAGONRISE: &str = "03000000790000000600000007010000,USB Gamepad,a:b2,b:b1,back:b8,\
        dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,leftshoulder:b4,leftstick:b10,\
        lefttrigger:b6,leftx:a0,lefty:a1,rightshoulder:b5,rightstick:b11,righttrigger:b7,\
        rightx:a3,righty:a4,start:b9,x:b3,y:b0,platform:Linux,";

    /// A cheap USB pad as hid-generic shows it: BTN_TRIGGER and on, and X,
    /// Y, Z, RX, RZ and a hat.
    fn generic() -> Capabilities {
        Capabilities {
            keys: (0x120..0x12c).collect(),
            axes: [0x00, 0x01, 0x02, 0x03, 0x05, 0x10, 0x11]
                .into_iter()
                .map(|c| if c >= 0x10 { (c, -1, 1) } else { (c, 0, 255) })
                .collect(),
        }
    }

    #[test]
    fn reads_linux_entries_with_ids() {
        let db = GamepadDb::parse(&format!(
            "# a comment\n{DRAGONRISE}\n\
             03000000790000000600000007010000,USB Gamepad,a:b0,platform:Windows,\n\
             030000007e0500000920000000026803,hidapi,a:b1,platform:Linux,\n\
             05000000505320436f6e74726f6c6c65,named,a:b1,platform:Linux,\n\
             0300a1b2790000000600000007010000,crc,a:b1,platform:Linux,\n"
        ));
        assert_eq!(
            db.len(),
            1,
            "Windows, hidapi, name and CRC entries are left out"
        );
    }

    #[test]
    fn numbers_controls_like_sdl() {
        let mut caps = generic();
        caps.keys.push(0x10); // KEY_Q: keys under BTN_JOYSTICK come last
        let buttons = button_codes(&caps);
        assert_eq!(buttons[0], 0x120);
        assert_eq!(*buttons.last().unwrap(), 0x10);
        assert_eq!(axis_codes(&caps), [0x00, 0x01, 0x02, 0x03, 0x05]);
        assert_eq!(hat_codes(&caps), [ABS_HAT0X]);
    }

    #[test]
    fn a_generic_pad_gets_its_entrys_layout() {
        let db = GamepadDb::parse(DRAGONRISE);
        let caps = generic();
        let layout = db.layout([3, 0x79, 6, 0x107], &caps).unwrap();
        assert!(
            db.layout([3, 0x79, 6, 0x108], &caps).is_none(),
            "another version"
        );
        let centred = [(ABS_X, 128), (ABS_Y, 128), (0x03, 128), (0x05, 128)].into();
        let mut pad = PadInputs::new(layout, &caps, centred);
        pad.key(0x122, true); // b2
        pad.key(0x126, true); // b6: the left trigger, a button here
        pad.abs(0x05, 0); // a4: right stick up
        pad.abs(ABS_HAT0X, -1);
        pad.update();
        let s = pad.state;
        assert!(s.pressed(PadButton::South));
        assert!(s.pressed(PadButton::LeftTrigger));
        assert!(s.pressed(PadButton::DpadLeft));
        assert_eq!(s.axis(PadAxis::LeftTrigger), i16::MAX);
        assert_eq!(s.axis(PadAxis::RightY), -32768);
        assert_eq!(s.buttons.count_ones(), 3);
    }

    #[test]
    fn half_axes_and_inverted_axes() {
        let db = GamepadDb::parse(
            "03000000790000000600000000000000,Odd,dpup:-a1,dpdown:+a1,-leftx:a2,+leftx:a3,\
             righty:a0~,platform:Linux,",
        );
        let caps = generic();
        let mut pad = PadInputs::new(
            db.layout([3, 0x79, 6, 0x107], &caps).unwrap(),
            &caps,
            [(0x00, 255), (0x01, 0), (0x02, 255), (0x03, 0)].into(),
        );
        pad.update();
        let s = pad.state;
        assert!(s.pressed(PadButton::DpadUp));
        assert!(!s.pressed(PadButton::DpadDown));
        assert_eq!(
            s.axis(PadAxis::LeftX),
            -32768,
            "-leftx from a2 at its maximum"
        );
        assert_eq!(s.axis(PadAxis::RightY), -32768, "a0 inverted");
    }

    #[test]
    fn the_shipped_database_parses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../policy/gamepads/gamecontrollerdb.txt");
        let db = GamepadDb::load_from(&path).unwrap();
        assert!(db.len() > 500, "{} entries", db.len());
        // A DualSense on hid-playstation.
        assert!(db.mappings.contains_key(&[3, 0x054c, 0x0ce6, 0x8111]));
    }
}
