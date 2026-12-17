use crate::pad::{Capabilities, Layout, PadInputs, PadState};
use crate::pointer::{self, Frames, Mouse, Touchpad};
use crate::sdl::GamepadDb;
use crate::{Bus, DeviceKind, InputDevice, InputEvent, KeyboardKey, Pointer, RawKey, Repeater};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use matte_ipc::Action;
use matte_policy::Keymap;

const EV_SYN: u16 = 0x00;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_LED: u16 = 0x11;
const EV_FF: u16 = 0x15;
const FF_RUMBLE: u16 = 0x50;
const ABS_MAX: u16 = 0x3f;
const LED_CAPSL: u16 = 1;
const KEY_Q: u16 = 16;
const KEY_A: u16 = 30;
const KEY_Z: u16 = 44;
const KEY_SPACE: u16 = 57;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_CAPSLOCK: u16 = 58;
const KEY_LEFTCTRL: u16 = 29;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_LEFTALT: u16 = 56;
const KEY_RIGHTALT: u16 = 100;
const MODIFIER_KEYS: [u16; 6] = [
    KEY_LEFTSHIFT,
    KEY_RIGHTSHIFT,
    KEY_LEFTCTRL,
    KEY_RIGHTCTRL,
    KEY_LEFTALT,
    KEY_RIGHTALT,
];
const KEY_POWER: u16 = 116;
const KEY_ESC: u16 = 1;
const KEY_HOMEPAGE: u16 = 172;
/// EVIOCGPROP's INPUT_PROP_DIRECT: a touchscreen, not a touchpad.
const INPUT_PROP_DIRECT: u16 = 0x01;
const BTN_TRIGGER: u16 = 0x120;
const BTN_SOUTH: u16 = 0x130;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const KEY_MAX: usize = 0x2ff;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// Names of the key codes our keymaps may refer to (linux/input-event-codes.h).
const KEY_NAMES: &[(u16, &str)] = &[
    (1, "KEY_ESC"),
    (2, "KEY_1"),
    (3, "KEY_2"),
    (4, "KEY_3"),
    (5, "KEY_4"),
    (6, "KEY_5"),
    (7, "KEY_6"),
    (8, "KEY_7"),
    (9, "KEY_8"),
    (10, "KEY_9"),
    (11, "KEY_0"),
    (12, "KEY_MINUS"),
    (13, "KEY_EQUAL"),
    (16, "KEY_Q"),
    (17, "KEY_W"),
    (18, "KEY_E"),
    (19, "KEY_R"),
    (20, "KEY_T"),
    (21, "KEY_Y"),
    (22, "KEY_U"),
    (23, "KEY_I"),
    (24, "KEY_O"),
    (25, "KEY_P"),
    (26, "KEY_LEFTBRACE"),
    (27, "KEY_RIGHTBRACE"),
    (30, "KEY_A"),
    (31, "KEY_S"),
    (32, "KEY_D"),
    (33, "KEY_F"),
    (34, "KEY_G"),
    (35, "KEY_H"),
    (36, "KEY_J"),
    (37, "KEY_K"),
    (38, "KEY_L"),
    (39, "KEY_SEMICOLON"),
    (40, "KEY_APOSTROPHE"),
    (41, "KEY_GRAVE"),
    (42, "KEY_LEFTSHIFT"),
    (43, "KEY_BACKSLASH"),
    (44, "KEY_Z"),
    (45, "KEY_X"),
    (46, "KEY_C"),
    (47, "KEY_V"),
    (48, "KEY_B"),
    (49, "KEY_N"),
    (50, "KEY_M"),
    (51, "KEY_COMMA"),
    (52, "KEY_DOT"),
    (53, "KEY_SLASH"),
    (54, "KEY_RIGHTSHIFT"),
    (14, "KEY_BACKSPACE"),
    (28, "KEY_ENTER"),
    (57, "KEY_SPACE"),
    (86, "KEY_102ND"),
    (96, "KEY_KPENTER"),
    (102, "KEY_HOME"),
    (103, "KEY_UP"),
    (105, "KEY_LEFT"),
    (106, "KEY_RIGHT"),
    (108, "KEY_DOWN"),
    (113, "KEY_MUTE"),
    (114, "KEY_VOLUMEDOWN"),
    (115, "KEY_VOLUMEUP"),
    (116, "KEY_POWER"),
    (119, "KEY_PAUSE"),
    (127, "KEY_COMPOSE"),
    (128, "KEY_STOP"),
    (139, "KEY_MENU"),
    (158, "KEY_BACK"),
    (164, "KEY_PLAYPAUSE"),
    (168, "KEY_REWIND"),
    (172, "KEY_HOMEPAGE"),
    (207, "KEY_PLAY"),
    (208, "KEY_FASTFORWARD"),
    (0x160, "KEY_OK"),
    (0x166, "KEY_INFO"),
    (0x170, "KEY_LANGUAGE"),
    (0x172, "KEY_SUBTITLE"),
    (0x188, "KEY_AUDIO"),
    (0x161, "KEY_SELECT"),
    (104, "KEY_PAGEUP"),
    (109, "KEY_PAGEDOWN"),
    (0x16a, "KEY_PROGRAM"),
    (0x16d, "KEY_EPG"),
    (0x192, "KEY_CHANNELUP"),
    (0x193, "KEY_CHANNELDOWN"),
    // Game controllers. Positional names: SOUTH is the bottom face button
    // (A on Xbox, Cross on PlayStation). Generic HID joysticks number
    // their buttons from TRIGGER instead.
    (0x120, "BTN_TRIGGER"),
    (0x121, "BTN_THUMB"),
    (0x130, "BTN_SOUTH"),
    (0x131, "BTN_EAST"),
    (0x133, "BTN_NORTH"),
    (0x134, "BTN_WEST"),
    (0x136, "BTN_TL"),
    (0x137, "BTN_TR"),
    (0x13a, "BTN_SELECT"),
    (0x13b, "BTN_START"),
    (0x13c, "BTN_MODE"),
    (0x220, "BTN_DPAD_UP"),
    (0x221, "BTN_DPAD_DOWN"),
    (0x222, "BTN_DPAD_LEFT"),
    (0x223, "BTN_DPAD_RIGHT"),
];

pub fn key_name(code: u16) -> Option<&'static str> {
    KEY_NAMES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n)
}

/// Resolve policy once at startup. Numeric entries can add any kernel
/// code and take precedence over a name for the same key.
fn evdev_actions(map: &Keymap) -> HashMap<u16, Action> {
    let mut actions: HashMap<_, _> = KEY_NAMES
        .iter()
        .filter_map(|&(code, name)| map.lookup(name).map(|action| (code, action)))
        .collect();
    actions.extend(map.keys.iter().filter_map(|(key, &action)| {
        let code: u16 = key.parse().ok()?;
        (usize::from(code) <= KEY_MAX).then_some((code, action))
    }));
    actions
}

/// `struct input_event` on 64-bit Linux.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawEvent {
    tv_sec: libc::c_long,
    tv_usec: libc::c_long,
    kind: u16,
    code: u16,
    value: i32,
}

const fn ioc_read(nr: u8, size: usize) -> libc::c_ulong {
    ((2 as libc::c_ulong) << 30)
        | ((size as libc::c_ulong) << 16)
        | ((b'E' as libc::c_ulong) << 8)
        | nr as libc::c_ulong
}

fn device_name(f: &File) -> String {
    let mut buf = [0u8; 256];
    // EVIOCGNAME(len)
    let r = unsafe { libc::ioctl(f.as_raw_fd(), ioc_read(0x06, buf.len()), buf.as_mut_ptr()) };
    if r <= 0 {
        return "unknown".into();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(r as usize);
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// EVIOCGID: how the device is attached and who made it (`struct
/// input_id`: bustype, vendor, product, version).
fn device_id(f: &File) -> Option<[u16; 4]> {
    let mut id = [0u16; 4];
    let r = unsafe {
        libc::ioctl(
            f.as_raw_fd(),
            ioc_read(0x02, std::mem::size_of_val(&id)),
            id.as_mut_ptr(),
        )
    };
    (r >= 0).then_some(id)
}

/// A device's stable key (`InputDevice::key`).
pub fn device_key(bus: Bus, vendor: u16, product: u16, name: &str) -> String {
    let bus = match bus {
        Bus::Usb => "usb",
        Bus::Bluetooth => "bluetooth",
        Bus::BuiltIn => "built-in",
        Bus::Virtual => "virtual",
        Bus::Other => "other",
    };
    format!("{bus}:{vendor:04x}:{product:04x}:{name}")
}

/// What a node's controls besides its keys say.
#[derive(Debug, Clone, Copy, Default)]
struct Pointing {
    /// Relative X and Y.
    rel: bool,
    /// Absolute X and Y.
    abs: bool,
    /// A touchscreen or a tablet: absolute on the screen itself.
    direct: bool,
}

fn classify(
    has: impl Fn(u16) -> bool,
    has_hat: bool,
    remote: &HashMap<u16, Action>,
    pointing: Pointing,
) -> Option<DeviceKind> {
    if [KEY_Q, KEY_A, KEY_Z, KEY_SPACE].into_iter().all(&has) {
        Some(DeviceKind::Keyboard)
    } else if has_hat
        || [
            BTN_SOUTH,
            BTN_TRIGGER,
            BTN_DPAD_UP,
            BTN_DPAD_DOWN,
            BTN_DPAD_LEFT,
            BTN_DPAD_RIGHT,
        ]
        .into_iter()
        .any(&has)
    {
        Some(DeviceKind::Gamepad)
    } else if remote.keys().any(|&code| code != KEY_POWER && has(code)) {
        Some(DeviceKind::Remote)
    } else if pointing.rel && has(pointer::BTN_LEFT) {
        Some(DeviceKind::Mouse)
    } else if pointing.abs && !pointing.direct && has(pointer::BTN_TOOL_FINGER) {
        Some(DeviceKind::Touchpad)
    } else {
        None
    }
}

fn bits<const N: usize>(file: &File, nr: u8) -> std::io::Result<[u8; N]> {
    let mut bits = [0; N];
    let r = unsafe { libc::ioctl(file.as_raw_fd(), ioc_read(nr, N), bits.as_mut_ptr()) };
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(bits)
    }
}

fn has_bit(bits: &[u8], code: u16) -> bool {
    bits[usize::from(code) / 8] & (1 << (code % 8)) != 0
}

/// A node's role, and whether it also moves a pointer (a keyboard with a
/// touchpad's mouse on the same node, an air-mouse remote).
fn kind(f: &File, remote: &HashMap<u16, Action>) -> std::io::Result<Option<(DeviceKind, bool)>> {
    // EVIOCGBIT(EV_KEY, len), EVIOCGBIT(EV_REL), EVIOCGBIT(EV_ABS), EVIOCGPROP
    let keys = bits::<{ KEY_MAX / 8 + 1 }>(f, 0x20 + EV_KEY as u8)?;
    let rel = bits::<2>(f, 0x20 + pointer::EV_REL as u8).unwrap_or_default();
    let abs = bits::<{ ABS_MAX as usize / 8 + 1 }>(f, 0x20 + EV_ABS as u8).unwrap_or_default();
    let props = bits::<4>(f, 0x09).unwrap_or_default();
    let has_hat = abs_range(f, ABS_HAT0X).is_some() || abs_range(f, ABS_HAT0Y).is_some();
    let pointing = Pointing {
        rel: has_bit(&rel, pointer::REL_X) && has_bit(&rel, pointer::REL_Y),
        abs: has_bit(&abs, ABS_X) && has_bit(&abs, ABS_Y),
        direct: has_bit(&props, INPUT_PROP_DIRECT),
    };
    let has = |code| has_bit(&keys, code);
    Ok(classify(has, has_hat, remote, pointing)
        .map(|kind| (kind, pointing.rel && has(pointer::BTN_LEFT))))
}

/// A mouse's wheels (EVIOCGBIT(EV_REL)).
fn open_mouse(f: &File) -> Mouse {
    let rel = bits::<2>(f, 0x20 + pointer::EV_REL as u8).unwrap_or_default();
    Mouse {
        hi_res_wheel: has_bit(&rel, pointer::REL_WHEEL_HI_RES),
        hi_res_hwheel: has_bit(&rel, pointer::REL_HWHEEL_HI_RES),
    }
}

/// A touchpad's scale (EVIOCGABS's resolution and range).
fn open_touchpad(f: &File) -> Touchpad {
    let info = |axis| abs_info(f, axis).unwrap_or_default();
    let (x, y) = (info(ABS_X), info(ABS_Y));
    Touchpad::new((x[5], y[5]), (x[2] - x[1], y[2] - y[1]))
}

#[derive(Default)]
struct Modifiers {
    held: [bool; MODIFIER_KEYS.len()],
    caps_lock: bool,
}

impl Modifiers {
    fn key(&mut self, code: u16, pressed: bool) -> bool {
        if code == KEY_CAPSLOCK {
            self.caps_lock ^= pressed;
        } else if let Some(i) = MODIFIER_KEYS.iter().position(|&key| key == code) {
            self.held[i] = pressed;
        } else {
            return false;
        }
        true
    }

    fn resync(&mut self, keys: Option<&[u8]>, caps_led: Option<bool>) {
        self.held = MODIFIER_KEYS.map(|code| keys.is_some_and(|bits| has_bit(bits, code)));
        self.caps_lock = caps_led.unwrap_or(self.caps_lock);
    }

    fn stroke(&self, name: &'static str) -> KeyboardKey {
        let [left_shift, right_shift, left_ctrl, right_ctrl, left_alt, right_alt] = self.held;
        let ctrl = left_ctrl || right_ctrl;
        KeyboardKey {
            device: 0,
            name,
            shift: left_shift || right_shift,
            alt_gr: right_alt || ctrl && left_alt,
            ctrl,
            caps_lock: self.caps_lock,
        }
    }
}

fn resync_keyboard(file: &File, keys: &mut Modifiers, caps_led: bool) {
    // EVIOCGKEY and EVIOCGLED. The lock state is ours on devices without
    // a writable Caps Lock LED.
    let held = bits::<{ KEY_MAX / 8 + 1 }>(file, 0x18).ok();
    let caps = caps_led
        .then(|| bits::<1>(file, 0x19).ok())
        .flatten()
        .map(|leds| has_bit(&leds, LED_CAPSL));
    keys.resync(held.as_ref().map(|bits| bits.as_slice()), caps);
}

/// A controller's keys held and axes now (EVIOCGKEY, EVIOCGABS), after the
/// kernel dropped events.
fn resync_gamepad(file: &File, inputs: &mut PadInputs) {
    inputs.reset();
    if let Ok(held) = bits::<{ KEY_MAX / 8 + 1 }>(file, 0x18) {
        for code in (0..=KEY_MAX as u16).filter(|&c| has_bit(&held, c)) {
            inputs.key(code, true);
        }
    }
    for code in inputs.axes() {
        if let Some(v) = abs_value(file, code) {
            inputs.abs(code, v);
        }
    }
}

fn set_caps_led(mut file: &File, enabled: bool) -> std::io::Result<()> {
    let events = [
        RawEvent {
            kind: EV_LED,
            code: LED_CAPSL,
            value: i32::from(enabled),
            ..Default::default()
        },
        RawEvent {
            kind: EV_SYN,
            code: SYN_REPORT,
            ..Default::default()
        },
    ];
    let bytes = unsafe {
        std::slice::from_raw_parts(events.as_ptr().cast::<u8>(), std::mem::size_of_val(&events))
    };
    file.write_all(bytes)
}

/// An axis' struct input_absinfo (EVIOCGABS): value, minimum, maximum,
/// fuzz, flat, resolution.
fn abs_info(f: &File, axis: u16) -> Option<[i32; 6]> {
    let mut info = [0i32; 6];
    let r = unsafe {
        libc::ioctl(
            f.as_raw_fd(),
            ioc_read(0x40 + axis as u8, std::mem::size_of_val(&info)),
            info.as_mut_ptr(),
        )
    };
    (r >= 0).then_some(info)
}

/// An axis' range (EVIOCGABS), or None if the device has no such axis.
fn abs_range(f: &File, axis: u16) -> Option<(i32, i32)> {
    abs_info(f, axis)
        .filter(|info| info[2] > info[1])
        .map(|info| (info[1], info[2]))
}

/// An axis' position now (EVIOCGABS).
fn abs_value(f: &File, axis: u16) -> Option<i32> {
    let mut info = [0i32; 6];
    let r = unsafe {
        libc::ioctl(
            f.as_raw_fd(),
            ioc_read(0x40 + axis as u8, std::mem::size_of_val(&info)),
            info.as_mut_ptr(),
        )
    };
    (r >= 0).then_some(info[0])
}

/// A controller's keys and axes, and where its axes are now.
fn capabilities(f: &File) -> std::io::Result<(Capabilities, HashMap<u16, i32>)> {
    let keys = bits::<{ KEY_MAX / 8 + 1 }>(f, 0x20 + EV_KEY as u8)?;
    let abs = bits::<{ ABS_MAX as usize / 8 + 1 }>(f, 0x20 + EV_ABS as u8)?;
    let mut caps = Capabilities {
        keys: (0..=KEY_MAX as u16)
            .filter(|&c| has_bit(&keys, c))
            .collect(),
        axes: Vec::new(),
    };
    let mut values = HashMap::new();
    for code in (0..=ABS_MAX).filter(|&c| has_bit(&abs, c)) {
        if let Some((min, max)) = abs_range(f, code) {
            caps.axes.push((code, min, max));
            if let Some(v) = abs_value(f, code) {
                values.insert(code, v);
            }
        }
    }
    Ok((caps, values))
}

/// Whether the node can rumble (EVIOCGBIT(EV_FF)).
fn can_rumble(f: &File) -> bool {
    bits::<16>(f, 0x20 + EV_FF as u8).is_ok_and(|ff| has_bit(&ff, FF_RUMBLE))
}

/// The kernel driver of an event node's device: "xpad", "playstation",
/// "hid-generic"... (`/sys/class/input/eventN/device/device/driver`).
fn driver(sys_input: &Path, node: &Path) -> Option<String> {
    let link = sys_input
        .join(node.file_name()?)
        .join("device/device/driver");
    let target = std::fs::read_link(link).ok()?;
    Some(target.file_name()?.to_str()?.to_string())
}

/// `struct ff_effect` (linux/input.h) holding a rumble: the union's
/// largest member, `ff_periodic_effect`, ends with a pointer, so the union
/// starts 8-byte aligned, at 16, after 2 bytes of padding.
#[repr(C)]
struct FfEffect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger: [u16; 2],
    /// Length and delay, in ms.
    replay: [u16; 2],
    _pad: u16,
    /// `ff_rumble_effect`: strong (low frequency) and weak magnitudes.
    rumble: [u16; 2],
    /// The rest of `ff_periodic_effect`: its fields up to `custom_len`.
    _periodic: [u16; 8],
    _custom_len: u32,
    _custom_data: *const i16,
}

const fn ioc_write(nr: u8, size: usize) -> libc::c_ulong {
    ((1 as libc::c_ulong) << 30)
        | ((size as libc::c_ulong) << 16)
        | ((b'E' as libc::c_ulong) << 8)
        | nr as libc::c_ulong
}

/// Upload a rumble effect (EVIOCSFF) as `id` (None: a new one) and play
/// it, or stop it if both motors are off. Returns the effect's id.
///
/// A stop is only a stop: uploading a playing effect again makes
/// ff-memless take it for one not yet playing, and the stop right after
/// then leaves the motors running.
fn rumble(
    file: &File,
    id: Option<i16>,
    strong: u16,
    weak: u16,
    length: Duration,
) -> std::io::Result<Option<i16>> {
    if strong == 0 && weak == 0 {
        if let Some(id) = id {
            play(file, id, false)?;
        }
        return Ok(id);
    }
    let mut effect = FfEffect {
        kind: FF_RUMBLE,
        id: id.unwrap_or(-1),
        direction: 0,
        trigger: [0; 2],
        replay: [length.as_millis().min(u128::from(u16::MAX)) as u16, 0],
        rumble: [strong, weak],
        _pad: 0,
        _periodic: [0; 8],
        _custom_len: 0,
        _custom_data: std::ptr::null(),
    };
    let r = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            ioc_write(0x80, std::mem::size_of::<FfEffect>()),
            &mut effect,
        )
    };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    play(file, effect.id, true)?;
    Ok(Some(effect.id))
}

/// Start or stop uploaded effect `id`.
fn play(mut file: &File, id: i16, on: bool) -> std::io::Result<()> {
    let play = RawEvent {
        kind: EV_FF,
        code: id as u16,
        value: i32::from(on),
        ..Default::default()
    };
    let bytes = unsafe {
        std::slice::from_raw_parts(
            (&play as *const RawEvent).cast::<u8>(),
            std::mem::size_of_val(&play),
        )
    };
    file.write_all(bytes)
}

/// A controller apps can read whole (decision 0064).
#[derive(Debug)]
struct Gamepad {
    inputs: PadInputs,
    player: u8,
    /// The rumble effect uploaded, once one has been.
    effect: Option<i16>,
    can_rumble: bool,
    /// Its state changed since `take_pads`.
    changed: bool,
}

/// The reader's controllers, from another thread (the shell's UI): follow
/// their states or not, rumble one. The reader, blocked waiting for input,
/// is woken to do it.
#[derive(Debug)]
pub struct PadControl {
    wake: std::os::fd::OwnedFd,
    asked: std::sync::Mutex<Asked>,
}

#[derive(Debug, Default)]
struct Asked {
    report: Option<bool>,
    /// Capture the keyboards, the mice and touchpads.
    capture: Option<(bool, bool)>,
    rumbles: Vec<(u64, u16, u16, Duration)>,
}

impl PadControl {
    fn new() -> std::io::Result<Self> {
        use std::os::fd::FromRawFd;
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            wake: unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) },
            asked: Default::default(),
        })
    }

    /// `EvdevReader::report_pads`.
    pub fn report(&self, on: bool) {
        self.ask(|a| a.report = Some(on));
    }

    /// `EvdevReader::capture`.
    pub fn capture(&self, keyboard: bool, mouse: bool) {
        self.ask(|a| a.capture = Some((keyboard, mouse)));
    }

    /// `EvdevReader::rumble`.
    pub fn rumble(&self, id: u64, strong: u16, weak: u16, length: Duration) {
        self.ask(|a| a.rumbles.push((id, strong, weak, length)));
    }

    fn ask(&self, f: impl FnOnce(&mut Asked)) {
        if let Ok(mut a) = self.asked.lock() {
            f(&mut a);
        }
        let one = 1u64.to_ne_bytes();
        unsafe { libc::write(self.wake.as_raw_fd(), one.as_ptr().cast(), one.len()) };
    }

    fn take(&self) -> Asked {
        let mut n = [0u8; 8];
        unsafe { libc::read(self.wake.as_raw_fd(), n.as_mut_ptr().cast(), n.len()) };
        self.asked
            .lock()
            .map(|mut a| std::mem::take(&mut *a))
            .unwrap_or_default()
    }
}

/// What the reader knows of a controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadInfo {
    /// The `InputDevice::id` of its node.
    pub id: u64,
    pub name: String,
    /// 1 for the first controller connected, 2 for the second... A number
    /// is given again once its controller leaves.
    pub player: u8,
    pub rumble: bool,
}

/// A controller's analog stick and hat, turned into D-pad presses: one
/// direction per axis at a time, like the buttons.
#[derive(Debug, Default)]
struct Pad {
    /// Left stick ranges (X, Y).
    stick: [Option<(i32, i32)>; 2],
    /// Current direction per axis (-1, 0, 1): stick X, stick Y, hat X, hat Y.
    dir: [i8; 4],
}

impl Pad {
    /// The D-pad key events (code, pressed) for one absolute-axis event.
    fn axis(&mut self, code: u16, value: i32) -> Vec<(u16, i32)> {
        let (slot, new) = match code {
            ABS_X | ABS_Y => {
                let i = (code - ABS_X) as usize;
                let Some((min, max)) = self.stick[i] else {
                    return vec![];
                };
                // -1..1 from the centre. Pressed past 60%, released under
                // 30%: a stick resting near the threshold doesn't chatter.
                let v = (2.0 * (i64::from(value) - i64::from(min)) as f32
                    / (i64::from(max) - i64::from(min)) as f32)
                    - 1.0;
                let old = self.dir[i];
                let new = if v > 0.6 {
                    1
                } else if v < -0.6 {
                    -1
                } else if v.abs() < 0.3 {
                    0
                } else {
                    old
                };
                (i, new)
            }
            ABS_HAT0X | ABS_HAT0Y => (2 + (code - ABS_HAT0X) as usize, value.signum() as i8),
            _ => return vec![],
        };
        let old = std::mem::replace(&mut self.dir[slot], new);
        if old == new {
            return vec![];
        }
        let key = |d: i8| match (slot % 2, d) {
            (0, -1) => BTN_DPAD_LEFT,
            (0, _) => BTN_DPAD_RIGHT,
            (_, -1) => BTN_DPAD_UP,
            _ => BTN_DPAD_DOWN,
        };
        let mut out = Vec::new();
        if old != 0 {
            out.push((key(old), 0));
        }
        if new != 0 {
            out.push((key(new), 1));
        }
        out
    }
}

struct Device {
    id: u64,
    path: PathBuf,
    info: InputDevice,
    file: File,
    pad: Option<Pad>,
    gamepad: Option<Gamepad>,
    keyboard: Option<Modifiers>,
    /// Its pointer: a mouse, or a keyboard's or remote's on the same node.
    mouse: Option<Mouse>,
    touchpad: Option<Touchpad>,
    caps_led: bool,
    /// The kernel dropped events (SYN_DROPPED): ignore the rest of that
    /// packet, up to the next SYN_REPORT.
    dropping: bool,
}

/// Without inotify (an odd development kernel), how often /dev/input is
/// read again for new devices. With it, it is read only when it changes
/// (a node made, removed, or its permissions set, which also covers a node
/// that couldn't be opened when it appeared).
const RESCAN_POLLING: Duration = Duration::from_secs(2);

/// inotify on the input directory: a new device is seen at once.
/// ATTRIB: devtmpfs creates the node, then its mode may change.
fn dir_watch(dir: &Path) -> Option<matte_watch::DirWatch> {
    let mask = matte_watch::IN_CREATE
        | matte_watch::IN_ATTRIB
        | matte_watch::IN_DELETE
        | matte_watch::IN_MOVED_TO;
    match matte_watch::DirWatch::new(dir, mask) {
        Ok(w) => Some(w),
        Err(e) => {
            log::warn!(
                "input: no inotify on {} ({e}); looking for devices every {RESCAN_POLLING:?}",
                dir.display()
            );
            None
        }
    }
}

/// Reads every remote, keyboard and game controller under a directory.
pub struct EvdevReader {
    dir: PathBuf,
    keymap: HashMap<u16, Action>,
    gamepad: HashMap<u16, Action>,
    devices: Vec<Device>,
    /// Nodes that aren't remotes, keyboards or controllers, with their
    /// inode: a node recreated for another device has a new one.
    ignored: Vec<(PathBuf, u64)>,
    repeater: Repeater,
    /// A release must match the control that started the repeat.
    repeat_from: Option<(u64, u16, u16)>, // device, event type, physical code
    next_id: u64,
    last_scan: Option<Instant>,
    watch: Option<matte_watch::DirWatch>,
    /// A device came or went since `take_devices_changed`.
    devices_changed: bool,
    /// Which control of a controller is which.
    db: GamepadDb,
    /// `/sys/class/input`: the driver of each node.
    sys_input: PathBuf,
    /// Controllers' states are wanted (`report_pads`).
    report_pads: bool,
    /// What other threads ask of the controllers.
    control: std::sync::Arc<PadControl>,
    /// An app captures the keyboards, the mice and touchpads (decision
    /// 0069): their keys and motion go to `take_raw`, not to actions.
    capture_keys: bool,
    capture_mouse: bool,
    raw_keys: Vec<RawKey>,
    frames: Frames,
}

impl EvdevReader {
    pub fn new(dir: impl AsRef<Path>, keymap: Keymap, gamepad: Keymap) -> Self {
        let (delay, rate) = keymap
            .repeat
            .as_ref()
            .map(|r| (r.delay_ms, r.rate_hz))
            .unwrap_or((400, 8));
        Self {
            dir: dir.as_ref().into(),
            keymap: evdev_actions(&keymap),
            gamepad: evdev_actions(&gamepad),
            devices: Vec::new(),
            ignored: Vec::new(),
            repeater: Repeater::new(delay, rate),
            repeat_from: None,
            next_id: 0,
            last_scan: None,
            watch: dir_watch(dir.as_ref()),
            devices_changed: true,
            db: GamepadDb::load(),
            sys_input: "/sys/class/input".into(),
            report_pads: false,
            control: std::sync::Arc::new(PadControl::new().expect("eventfd")),
            capture_keys: false,
            capture_mouse: false,
            raw_keys: Vec::new(),
            frames: Frames::default(),
        }
    }

    /// The devices in use, in the order they were found.
    pub fn devices(&self) -> Vec<InputDevice> {
        self.devices.iter().map(|d| d.info.clone()).collect()
    }

    /// The devices in use, if they changed since the last call.
    pub fn take_devices_changed(&mut self) -> Option<Vec<InputDevice>> {
        std::mem::take(&mut self.devices_changed).then(|| self.devices())
    }

    /// The controllers in use.
    pub fn pads(&self) -> Vec<PadInfo> {
        self.devices
            .iter()
            .filter_map(|d| {
                let g = d.gamepad.as_ref()?;
                Some(PadInfo {
                    id: d.id,
                    name: d.info.name.clone(),
                    player: g.player,
                    rumble: g.can_rumble,
                })
            })
            .collect()
    }

    /// Follow controllers' states, for an app that reads them: from now on
    /// `next_events` returns when one changes, and `take_pads` gives them.
    /// Off, the states are still kept but nothing waits on them.
    pub fn report_pads(&mut self, on: bool) {
        self.report_pads = on;
        for g in self.devices.iter_mut().filter_map(|d| d.gamepad.as_mut()) {
            // Turned on: every controller's state, a first time.
            g.changed = on;
        }
    }

    /// Each controller whose state changed since the last call, with it.
    pub fn take_pads(&mut self) -> Vec<(u64, PadState)> {
        self.devices
            .iter_mut()
            .filter_map(|d| {
                let g = d.gamepad.as_mut()?;
                std::mem::take(&mut g.changed).then_some((d.id, g.inputs.state))
            })
            .collect()
    }

    /// Capture the keyboards (`keyboard`), the mice and touchpads (`mouse`),
    /// for an app that reads them as they are (decision 0069): from now on
    /// their keys and motion are kept for `take_raw` and make no actions,
    /// but for the way out (Home: KEY_HOMEPAGE, or Ctrl+Alt+Esc). Off,
    /// what was kept goes; mice and touchpads are read and dropped.
    pub fn capture(&mut self, keyboard: bool, mouse: bool) {
        if !keyboard {
            self.raw_keys.clear();
        }
        if mouse && !self.capture_mouse {
            for t in self.devices.iter_mut().filter_map(|d| d.touchpad.as_mut()) {
                t.reset();
            }
        }
        if !mouse {
            self.frames.reset();
        }
        self.capture_keys = keyboard;
        self.capture_mouse = mouse;
    }

    /// The keys and pointer motion captured since the last call.
    pub fn take_raw(&mut self) -> (Vec<RawKey>, Vec<Pointer>) {
        (std::mem::take(&mut self.raw_keys), self.frames.take())
    }

    /// Rumble controller `id`: `strong` drives the low-frequency motor,
    /// `weak` the high-frequency one (0 to 65535), for `length`, or until
    /// the next call if it is zero. Both at 0 stop it.
    pub fn rumble(
        &mut self,
        id: u64,
        strong: u16,
        weak: u16,
        length: Duration,
    ) -> std::io::Result<()> {
        let unsupported = || std::io::Error::from(std::io::ErrorKind::Unsupported);
        let d = self
            .devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(unsupported)?;
        let g = d
            .gamepad
            .as_mut()
            .filter(|g| g.can_rumble)
            .ok_or_else(unsupported)?;
        g.effect = rumble(&d.file, g.effect, strong, weak, length)?;
        Ok(())
    }

    /// For another thread: follow the controllers, rumble them.
    pub fn control(&self) -> std::sync::Arc<PadControl> {
        self.control.clone()
    }

    /// Do what `PadControl` was asked.
    fn do_asked(&mut self) {
        let asked = self.control.take();
        if let Some(on) = asked.report {
            self.report_pads(on);
        }
        if let Some((keyboard, mouse)) = asked.capture {
            self.capture(keyboard, mouse);
        }
        for (id, strong, weak, length) in asked.rumbles {
            if let Err(e) = self.rumble(id, strong, weak, length) {
                log::debug!("input: controller {id} can't rumble: {e}");
            }
        }
    }

    /// The lowest player number no controller has.
    fn free_player(&self) -> u8 {
        (1..=u8::MAX)
            .find(|p| {
                !self
                    .devices
                    .iter()
                    .any(|d| d.gamepad.as_ref().is_some_and(|g| g.player == *p))
            })
            .unwrap_or(u8::MAX)
    }

    /// A controller's model: its layout from SDL's database, or else from
    /// the kernel's gamepad codes.
    fn open_gamepad(&self, file: &File, path: &Path, writable: bool) -> Option<Gamepad> {
        let (caps, values) = match capabilities(file) {
            Ok(c) => c,
            Err(e) => {
                log::debug!("input: cannot read controls of {}: {e}", path.display());
                return None;
            }
        };
        let id = device_id(file).unwrap_or_default();
        let driver = driver(&self.sys_input, path);
        let (layout, from) = match self.db.layout(id, &caps) {
            Some(l) => (l, "SDL's database"),
            None => (
                Layout::standard(&caps, driver.as_deref()),
                "the kernel's codes",
            ),
        };
        let can_rumble = writable && can_rumble(file);
        let player = self.free_player();
        log::info!(
            "input: {} is player {player}: layout from {from} (driver {}){}",
            path.display(),
            driver.as_deref().unwrap_or("unknown"),
            if can_rumble { ", rumbles" } else { "" }
        );
        Some(Gamepad {
            inputs: PadInputs::new(layout, &caps, values),
            player,
            effect: None,
            can_rumble,
            changed: self.report_pads,
        })
    }

    /// Pick up devices plugged in since the last scan. Cheap; called when
    /// inotify says the directory changed, and every so often anyway.
    fn rescan(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        use std::os::unix::fs::MetadataExt;
        let ino = |p: &Path| std::fs::metadata(p).map(|m| m.ino()).ok();
        // A node that went away (a mouse unplugged) frees its name: the
        // next device given it must be looked at, not skipped.
        self.ignored.retain(|(p, i)| ino(p) == Some(*i));
        for e in entries.flatten() {
            let path = e.path();
            let is_event = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("event"));
            if !is_event
                || self.devices.iter().any(|d| d.path == path)
                || self.ignored.iter().any(|(p, _)| *p == path)
            {
                continue;
            }
            let mut options = std::fs::OpenOptions::new();
            options.read(true).custom_flags_nonblock();
            let opened = options
                .write(true)
                .open(&path)
                .map(|file| (file, true))
                .or_else(|_| options.write(false).open(&path).map(|file| (file, false)));
            let (file, writable) = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    log::debug!("input: cannot open {}: {e}", path.display());
                    continue;
                }
            };
            let name = device_name(&file);
            let kind = match kind(&file, &self.keymap) {
                Ok(kind) => kind,
                Err(e) => {
                    log::debug!("input: cannot read capabilities of {}: {e}", path.display());
                    None
                }
            };
            if let Some((kind, pointing)) = kind {
                log::info!("input: using {} ({name}, {kind:?})", path.display());
                let mouse = (kind == DeviceKind::Mouse || pointing).then(|| open_mouse(&file));
                let touchpad = (kind == DeviceKind::Touchpad).then(|| open_touchpad(&file));
                let pad = (kind == DeviceKind::Gamepad).then(|| Pad {
                    stick: [abs_range(&file, ABS_X), abs_range(&file, ABS_Y)],
                    ..Default::default()
                });
                let gamepad = (kind == DeviceKind::Gamepad)
                    .then(|| self.open_gamepad(&file, &path, writable))
                    .flatten();
                let caps_led = kind == DeviceKind::Keyboard
                    && writable
                    && bits::<1>(&file, 0x20 + EV_LED as u8)
                        .is_ok_and(|leds| has_bit(&leds, LED_CAPSL));
                let keyboard = (kind == DeviceKind::Keyboard).then(|| {
                    let mut keys = Modifiers::default();
                    resync_keyboard(&file, &mut keys, caps_led);
                    keys
                });
                self.next_id += 1;
                let id = device_id(&file);
                let bus = id.map_or(Bus::Other, |i| Bus::from_bustype(i[0]));
                let (vendor, product) = id.map_or((0, 0), |i| (i[1], i[2]));
                let info = InputDevice {
                    key: device_key(bus, vendor, product, &name),
                    id: self.next_id,
                    name,
                    kind,
                    bus,
                };
                self.devices.push(Device {
                    id: self.next_id,
                    path,
                    info,
                    file,
                    pad,
                    gamepad,
                    keyboard,
                    mouse,
                    touchpad,
                    caps_led,
                    dropping: false,
                });
                self.devices_changed = true;
            } else {
                log::debug!("input: ignoring {} ({name})", path.display());
                if let Ok(metadata) = file.metadata() {
                    self.ignored.push((path, metadata.ino()));
                }
            }
        }
    }

    /// Block until at least one event is available, then return the batch.
    pub fn next_events(&mut self) -> Vec<InputEvent> {
        loop {
            let now = Instant::now();
            // Watched: at start, then only on the watch's events.
            let every = if self.watch.is_some() {
                None
            } else {
                Some(RESCAN_POLLING)
            };
            let due = match (self.last_scan, every) {
                (None, _) => true,
                (Some(t), Some(every)) => now.duration_since(t) > every,
                (Some(_), None) => false,
            };
            if due {
                self.rescan();
                self.last_scan = Some(now);
            }
            let timeout = match (self.repeater.timeout(now), every) {
                (Some(r), Some(e)) => Some(r.min(e)),
                (r, e) => r.or(e),
            };
            let timeout_ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as i32);
            let mut fds: Vec<libc::pollfd> = self
                .devices
                .iter()
                .map(|d| libc::pollfd {
                    fd: d.file.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            // Then what other threads ask, then the directory watch.
            fds.push(libc::pollfd {
                fd: self.control.wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            if let Some(w) = &self.watch {
                fds.push(libc::pollfd {
                    fd: w.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
            if fds[self.devices.len()].revents & libc::POLLIN != 0 {
                self.do_asked();
            }

            let mut out = Vec::new();
            let mut dead = Vec::new();
            for (i, pfd) in fds.iter().take(self.devices.len()).enumerate() {
                if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    dead.push(i);
                    continue;
                }
                if pfd.revents & libc::POLLIN == 0 {
                    continue;
                }
                let mut buf = [RawEvent::default(); 32];
                let bytes = unsafe {
                    std::slice::from_raw_parts_mut(
                        buf.as_mut_ptr() as *mut u8,
                        std::mem::size_of_val(&buf),
                    )
                };
                match (&self.devices[i].file).read(bytes) {
                    Ok(0) => dead.push(i),
                    Ok(n) => self.feed(
                        i,
                        &buf[..n / std::mem::size_of::<RawEvent>()],
                        Instant::now(),
                        &mut out,
                    ),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => dead.push(i),
                }
            }
            for i in dead.into_iter().rev() {
                self.remove(i);
            }
            if self.watch.as_ref().is_some_and(|w| !w.drain().is_empty()) {
                self.rescan();
                self.last_scan = Some(Instant::now());
            }
            if let Some(action) = self.repeater.poll(Instant::now()) {
                let pad = self.repeat_from.is_some_and(|(device, _, _)| {
                    self.devices
                        .iter()
                        .any(|d| d.id == device && d.pad.is_some())
                });
                out.push(InputEvent {
                    action: Some(action),
                    repeat: true,
                    pad,
                    ..Default::default()
                });
            }
            // An empty batch when only the devices changed: the caller
            // picks them up with `take_devices_changed`.
            let pads_changed = self.report_pads
                && self
                    .devices
                    .iter()
                    .any(|d| d.gamepad.as_ref().is_some_and(|g| g.changed));
            let raw = !self.raw_keys.is_empty() || self.frames.pending();
            if !out.is_empty() || self.devices_changed || pads_changed || raw {
                return out;
            }
        }
    }

    /// Events read from device `i`.
    fn feed(&mut self, i: usize, events: &[RawEvent], now: Instant, out: &mut Vec<InputEvent>) {
        let id = self.devices[i].id;
        for ev in events {
            let dev = &mut self.devices[i];
            if ev.kind == EV_SYN && ev.code == SYN_DROPPED {
                // The kernel's buffer overflowed: releases may be lost.
                // Forget what this device holds; keys pressed from now on
                // count again after the next SYN_REPORT.
                log::debug!("input: {} dropped events", dev.path.display());
                dev.dropping = true;
                if let Some(pad) = &mut dev.pad {
                    pad.dir = [0; 4];
                }
                self.let_go(id);
                continue;
            }
            if dev.dropping {
                if ev.kind == EV_SYN && ev.code == SYN_REPORT {
                    dev.dropping = false;
                    if let Some(keys) = &mut dev.keyboard {
                        resync_keyboard(&dev.file, keys, dev.caps_led);
                    }
                    if let Some(g) = &mut dev.gamepad {
                        resync_gamepad(&dev.file, &mut g.inputs);
                        if g.inputs.update() && self.report_pads {
                            g.changed = true;
                        }
                    }
                }
                continue;
            }
            // Mice and touchpads count only captured (decision 0069).
            if let Some(t) = &mut dev.touchpad {
                if self.capture_mouse {
                    match ev.kind {
                        EV_KEY if matches!(ev.value, 0 | 1) => t.key(ev.code, ev.value == 1),
                        EV_ABS => t.abs(ev.code, ev.value),
                        EV_SYN if ev.code == SYN_REPORT => t.frame(now, &mut self.frames),
                        _ => {}
                    }
                }
                continue;
            }
            if let Some(m) = &dev.mouse {
                let button = if ev.kind == EV_KEY { pointer::button(ev.code) } else { None };
                if ev.kind == pointer::EV_REL || button.is_some() {
                    if self.capture_mouse {
                        match button {
                            Some(bit) if matches!(ev.value, 0 | 1) => {
                                self.frames.button(bit, ev.value == 1)
                            }
                            Some(_) => {}
                            None => m.rel(ev.code, ev.value, &mut self.frames),
                        }
                    }
                    continue;
                }
                if dev.info.kind == DeviceKind::Mouse {
                    continue;
                }
            }
            // A captured keyboard: every key as it is, modifiers too, but for
            // the way out, which is Home.
            if self.capture_keys && ev.kind == EV_KEY {
                if let Some(modifiers) = &mut dev.keyboard {
                    if !matches!(ev.value, 0 | 1) {
                        continue;
                    }
                    let pressed = ev.value == 1;
                    modifiers.key(ev.code, pressed);
                    let [_, _, left_ctrl, right_ctrl, left_alt, right_alt] = modifiers.held;
                    let ctrl_alt = (left_ctrl || right_ctrl) && (left_alt || right_alt);
                    if pressed && (ev.code == KEY_HOMEPAGE || ev.code == KEY_ESC && ctrl_alt) {
                        for release in [false, true] {
                            out.push(InputEvent {
                                action: Some(Action::Home),
                                release,
                                ..Default::default()
                            });
                        }
                    } else {
                        self.raw_keys.push(RawKey { device: id, code: ev.code, pressed });
                    }
                    continue;
                }
            }
            if let Some(g) = &mut dev.gamepad {
                match ev.kind {
                    EV_KEY if matches!(ev.value, 0 | 1) => g.inputs.key(ev.code, ev.value == 1),
                    EV_ABS => g.inputs.abs(ev.code, ev.value),
                    EV_SYN if ev.code == SYN_REPORT && g.inputs.update() && self.report_pads => {
                        g.changed = true;
                    }
                    _ => {}
                }
            }
            let source = (id, ev.kind, ev.code);
            let keys = match ev.kind {
                EV_ABS => dev
                    .pad
                    .as_mut()
                    .map_or_else(Vec::new, |pad| pad.axis(ev.code, ev.value)),
                EV_KEY if matches!(ev.value, 0 | 1) => vec![(ev.code, ev.value)],
                _ => continue, // kernel autorepeat is ignored
            };
            for (code, value) in keys {
                if value == 0 && self.repeat_from == Some(source) {
                    self.repeater.release_all();
                    self.repeat_from = None;
                }
                let keyboard = if let Some(modifiers) = &mut dev.keyboard {
                    if modifiers.key(code, value == 1) {
                        if code == KEY_CAPSLOCK && value == 1 && dev.caps_led {
                            if let Err(e) = set_caps_led(&dev.file, modifiers.caps_lock) {
                                log::debug!(
                                    "input: cannot set Caps Lock LED on {}: {e}",
                                    dev.path.display()
                                );
                                dev.caps_led = false;
                            }
                        }
                        continue;
                    }
                    key_name(code).map(|name| KeyboardKey {
                        device: id,
                        ..modifiers.stroke(name)
                    })
                } else {
                    None
                };
                let action = dev
                    .pad
                    .as_ref()
                    .and_then(|_| self.gamepad.get(&code))
                    .or_else(|| self.keymap.get(&code))
                    .copied();
                if value != 1 {
                    if value == 0 && matches!(action, Some(Action::Ok | Action::Home)) {
                        out.push(InputEvent {
                            action,
                            release: true,
                            pad: dev.pad.is_some(),
                            ..Default::default()
                        });
                    }
                    continue;
                }
                if let Some(action) = action {
                    self.repeater.press(action, now);
                    self.repeat_from = action.repeats().then_some(source);
                }
                if action.is_some() || keyboard.is_some() {
                    out.push(InputEvent {
                        action,
                        keyboard,
                        erase: keyboard.is_some_and(|key| key.name == "KEY_BACKSPACE"),
                        submit: keyboard
                            .is_some_and(|key| matches!(key.name, "KEY_ENTER" | "KEY_KPENTER")),
                        pad: dev.pad.is_some(),
                        ..Default::default()
                    });
                }
            }
        }
    }

    /// Device `i` went away (unplugged, or an error reading it).
    fn remove(&mut self, i: usize) {
        let d = self.devices.remove(i);
        log::info!("input: {} went away", d.path.display());
        self.devices_changed = true;
        self.let_go(d.id);
    }

    fn let_go(&mut self, id: u64) {
        if self.repeat_from.is_some_and(|(device, _, _)| device == id) {
            self.repeater.release_all();
            self.repeat_from = None;
        }
    }
}

trait NonBlock {
    fn custom_flags_nonblock(&mut self) -> &mut Self;
}

impl NonBlock for std::fs::OpenOptions {
    fn custom_flags_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rumble_effect_is_laid_out_as_the_kernels() {
        // linux/input.h on 64 bits: the union at 16, 48 bytes in all.
        assert_eq!(std::mem::offset_of!(FfEffect, replay), 10);
        assert_eq!(std::mem::offset_of!(FfEffect, rumble), 16);
        assert_eq!(std::mem::offset_of!(FfEffect, _custom_len), 36);
        assert_eq!(std::mem::offset_of!(FfEffect, _custom_data), 40);
        assert_eq!(std::mem::size_of::<FfEffect>(), 48);
    }

    #[test]
    fn stick_and_hat_become_dpad_presses() {
        let mut pad = Pad {
            stick: [Some((-32768, 32767)), Some((-32768, 32767))],
            ..Default::default()
        };
        // Stick pushed right past 60%, wobbling, then back to the centre.
        assert_eq!(pad.axis(ABS_X, 25000), vec![(BTN_DPAD_RIGHT, 1)]);
        assert_eq!(pad.axis(ABS_X, 15000), vec![]); // between 30% and 60%: held
        assert_eq!(pad.axis(ABS_X, 2000), vec![(BTN_DPAD_RIGHT, 0)]);
        // Straight from right to left releases right first.
        pad.axis(ABS_X, 30000);
        assert_eq!(
            pad.axis(ABS_X, -30000),
            vec![(BTN_DPAD_RIGHT, 0), (BTN_DPAD_LEFT, 1)]
        );
        // Hat: -1 is up.
        assert_eq!(pad.axis(ABS_HAT0Y, -1), vec![(BTN_DPAD_UP, 1)]);
        assert_eq!(pad.axis(ABS_HAT0Y, 0), vec![(BTN_DPAD_UP, 0)]);
        // A controller without a stick ignores stick axes.
        assert_eq!(Pad::default().axis(ABS_Y, 30000), vec![]);
    }

    fn reader_with_two_keyboards() -> EvdevReader {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/keymaps/evdev.toml");
        let mut r = EvdevReader::new(
            "/nonexistent",
            Keymap::load_from(&path).unwrap(),
            Keymap::load_from(&path.with_file_name("gamepad.toml")).unwrap(),
        );
        for id in [1, 2] {
            let file = File::open("/dev/null").unwrap();
            r.devices.push(Device {
                id,
                path: format!("/dev/input/event{id}").into(),
                info: InputDevice {
                    key: format!("usb:0000:000{id}:Keyboard {id}"),
                    id,
                    name: format!("Keyboard {id}"),
                    kind: DeviceKind::Keyboard,
                    bus: Bus::Usb,
                },
                file,
                pad: None,
                gamepad: None,
                keyboard: Some(Modifiers::default()),
                mouse: None,
                touchpad: None,
                caps_led: false,
                dropping: false,
            });
        }
        r
    }

    fn key(code: u16, value: i32) -> RawEvent {
        RawEvent {
            kind: EV_KEY,
            code,
            value,
            ..Default::default()
        }
    }

    fn syn(code: u16) -> RawEvent {
        RawEvent {
            kind: EV_SYN,
            code,
            ..Default::default()
        }
    }

    #[test]
    fn unplugging_a_held_key_stops_its_repeat() {
        let mut r = reader_with_two_keyboards();
        let mut out = vec![];
        r.feed(0, &[key(103, 1), syn(SYN_REPORT)], Instant::now(), &mut out);
        assert_eq!(out[0].action, Some(matte_ipc::Action::Up));
        assert!(
            r.repeater.timeout(Instant::now()).is_some(),
            "Up repeats while held"
        );
        // Another device going away changes nothing.
        r.remove(1);
        assert!(r.repeater.timeout(Instant::now()).is_some());
        // The keyboard holding Up is unplugged: no release will ever come.
        r.remove(0);
        assert_eq!(r.repeater.timeout(Instant::now()), None);
        assert_eq!(
            r.repeater.poll(Instant::now() + Duration::from_secs(5)),
            None
        );
    }

    #[test]
    fn dropped_events_release_held_keys() {
        let mut r = reader_with_two_keyboards();
        let mut out = vec![];
        r.feed(0, &[key(103, 1), syn(SYN_REPORT)], Instant::now(), &mut out);
        // The release was among the events the kernel dropped.
        r.feed(
            0,
            &[syn(SYN_DROPPED), key(103, 1), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        );
        assert_eq!(
            r.repeater.timeout(Instant::now()),
            None,
            "nothing repeats after SYN_DROPPED"
        );
        assert_eq!(out.len(), 1, "the rest of the dropped packet is ignored");
        // Keys count again after the SYN_REPORT.
        r.feed(
            0,
            &[key(103, 0), key(103, 1), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert!(r.repeater.timeout(Instant::now()).is_some());
    }

    #[test]
    fn ok_reports_its_release_other_keys_dont() {
        let mut r = reader_with_two_keyboards();
        let ok = *r
            .keymap
            .iter()
            .find(|(_, a)| **a == matte_ipc::Action::Ok)
            .expect("OK mapped")
            .0;
        let mut out = vec![];
        r.feed(
            0,
            &[key(ok, 1), syn(SYN_REPORT), key(ok, 0), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        );
        let events: Vec<_> = out.iter().map(|e| (e.action, e.release)).collect();
        assert_eq!(
            events,
            [
                (Some(matte_ipc::Action::Ok), false),
                (Some(matte_ipc::Action::Ok), true)
            ]
        );
        out.clear();
        r.feed(
            0,
            &[key(103, 1), syn(SYN_REPORT), key(103, 0), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        );
        assert_eq!(out.len(), 1, "Up: its press only");
    }

    #[test]
    fn home_reports_its_release() {
        let mut r = reader_with_two_keyboards();
        let mut out = vec![];
        r.feed(
            0,
            &[key(102, 1), syn(SYN_REPORT), key(102, 0), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        ); // KEY_HOME
        let events: Vec<_> = out.iter().map(|e| (e.action, e.release)).collect();
        assert_eq!(
            events,
            [
                (Some(matte_ipc::Action::Home), false),
                (Some(matte_ipc::Action::Home), true)
            ]
        );
    }

    #[test]
    fn classifies_event_nodes_by_their_controls() {
        let r = reader_with_two_keyboards();
        let kind = |keys: &[u16], hat| {
            classify(|code| keys.contains(&code), hat, &r.keymap, Pointing::default())
        };
        assert_eq!(
            kind(&[KEY_Q, KEY_A, KEY_Z, KEY_SPACE, 103, 28], false),
            Some(DeviceKind::Keyboard)
        );
        assert_eq!(kind(&[103, 0x160], false), Some(DeviceKind::Remote)); // KEY_OK, no Enter
        assert_eq!(kind(&[0x161], false), Some(DeviceKind::Remote)); // KEY_SELECT
        assert_eq!(kind(&[115], false), Some(DeviceKind::Remote)); // separate volume node
        assert_eq!(
            kind(&[BTN_SOUTH, 103, 28], false),
            Some(DeviceKind::Gamepad)
        );
        assert_eq!(kind(&[BTN_DPAD_RIGHT], false), Some(DeviceKind::Gamepad));
        assert_eq!(kind(&[], true), Some(DeviceKind::Gamepad));
        assert_eq!(kind(&[KEY_POWER], false), None);
        // Buttons alone don't make a mouse or a touchpad: their motion does.
        assert_eq!(kind(&[0x110, 0x145], false), None);
        let pointing = |keys: &[u16], pointing| {
            classify(|code| keys.contains(&code), false, &r.keymap, pointing)
        };
        let rel = Pointing { rel: true, ..Default::default() };
        let abs = Pointing { abs: true, ..Default::default() };
        let screen = Pointing { abs: true, direct: true, ..Default::default() };
        assert_eq!(pointing(&[0x110, 0x111], rel), Some(DeviceKind::Mouse));
        assert_eq!(pointing(&[0x110, 0x145], abs), Some(DeviceKind::Touchpad));
        assert_eq!(pointing(&[0x145], screen), None); // a touchscreen
        // A keyboard with a pointer on the same node is a keyboard.
        assert_eq!(
            pointing(&[KEY_Q, KEY_A, KEY_Z, KEY_SPACE, 0x110], rel),
            Some(DeviceKind::Keyboard)
        );
    }

    fn rel(code: u16, value: i32) -> RawEvent {
        RawEvent {
            kind: pointer::EV_REL,
            code,
            value,
            ..Default::default()
        }
    }

    /// Keyboard 1, keyboard 2, and a mouse (device 3).
    fn reader_with_a_mouse() -> EvdevReader {
        let mut r = reader_with_two_keyboards();
        r.devices.push(Device {
            id: 3,
            path: "/dev/input/event3".into(),
            info: InputDevice {
                key: "usb:0000:0003:Mouse".into(),
                id: 3,
                name: "Mouse".into(),
                kind: DeviceKind::Mouse,
                bus: Bus::Usb,
            },
            file: File::open("/dev/null").unwrap(),
            pad: None,
            gamepad: None,
            keyboard: None,
            mouse: Some(Mouse::default()),
            touchpad: None,
            caps_led: false,
            dropping: false,
        });
        r
    }

    #[test]
    fn a_captured_keyboard_gives_every_key_but_the_way_out() {
        let mut r = reader_with_two_keyboards();
        let (mut out, now) = (vec![], Instant::now());
        r.capture(true, false);
        // Shift, then Home (KEY_HOME, the PC keyboard's Home): to the app.
        r.feed(0, &[key(KEY_LEFTSHIFT, 1), key(102, 1), key(102, 2), syn(SYN_REPORT)], now, &mut out);
        assert!(out.is_empty(), "{out:?}");
        let (keys, pointer) = r.take_raw();
        let codes: Vec<_> = keys.iter().map(|k| (k.device, k.code, k.pressed)).collect();
        assert_eq!(codes, [(1, KEY_LEFTSHIFT, true), (1, 102, true)]);
        assert!(pointer.is_empty());
        // Ctrl+Alt+Esc is Home, and the app doesn't get Esc.
        r.feed(1, &[key(KEY_LEFTCTRL, 1), key(KEY_RIGHTALT, 1), key(KEY_ESC, 1)], now, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|e| e.action == Some(Action::Home)));
        assert!(out[1].release);
        let (keys, _) = r.take_raw();
        assert!(keys.iter().all(|k| k.code != KEY_ESC), "{keys:?}");
        // Released: keys navigate again.
        r.capture(false, false);
        out.clear();
        r.feed(0, &[key(KEY_LEFTSHIFT, 0), key(103, 1), syn(SYN_REPORT)], now, &mut out);
        assert_eq!(out[0].action, Some(Action::Up));
        assert!(r.take_raw().0.is_empty());
    }

    #[test]
    fn a_mouse_counts_only_captured() {
        let mut r = reader_with_a_mouse();
        let (mut out, now) = (vec![], Instant::now());
        r.feed(2, &[rel(pointer::REL_X, 5), key(pointer::BTN_LEFT, 1), syn(SYN_REPORT)], now, &mut out);
        assert!(out.is_empty());
        assert!(r.take_raw().1.is_empty());
        r.capture(false, true);
        r.feed(2, &[rel(pointer::REL_X, 5), rel(pointer::REL_Y, -1), key(pointer::BTN_LEFT, 1), syn(SYN_REPORT)], now, &mut out);
        r.feed(2, &[key(pointer::BTN_LEFT, 0), syn(SYN_REPORT)], now, &mut out);
        assert!(out.is_empty());
        let (keys, pointer) = r.take_raw();
        assert!(keys.is_empty());
        let left = crate::pointer_buttons::LEFT;
        assert_eq!(
            pointer,
            [
                Pointer { dx: 5, dy: -1, ..Default::default() },
                Pointer { buttons: left, ..Default::default() },
                Pointer::default(),
            ]
        );
        // The keyboard isn't captured: it still navigates.
        r.feed(0, &[key(103, 1), syn(SYN_REPORT)], now, &mut out);
        assert_eq!(out[0].action, Some(Action::Up));
    }

    #[test]
    fn numeric_policy_codes_work_without_a_built_in_key_name() {
        let map = Keymap::parse(
            Path::new("remote.toml"),
            r#"
[keys]
"398" = "menu"
"#,
        )
        .unwrap();
        let mut reader = EvdevReader::new("/nonexistent", map.clone(), map);
        let mut devices = reader_with_two_keyboards().devices;
        devices[0].keyboard = None;
        reader.devices = devices;
        assert_eq!(key_name(398), None); // KEY_RED is outside our name table
        assert_eq!(
            classify(|code| code == 398, false, &reader.keymap, Pointing::default()),
            Some(DeviceKind::Remote)
        );
        let mut out = vec![];
        reader.feed(0, &[key(398, 1)], Instant::now(), &mut out);
        assert_eq!(
            out.first().and_then(|event| event.action),
            Some(matte_ipc::Action::Menu)
        );
    }

    #[test]
    fn releasing_another_control_mapped_to_the_same_action_keeps_repeat() {
        let mut r = reader_with_two_keyboards();
        let mut out = vec![];
        let now = Instant::now();
        r.feed(0, &[key(103, 1)], now, &mut out);
        r.feed(1, &[key(103, 0)], now, &mut out);
        assert_eq!(
            r.repeater.poll(now + Duration::from_secs(1)),
            Some(matte_ipc::Action::Up)
        );

        r.devices[1].pad = Some(Pad {
            stick: [None, Some((-100, 100))],
            ..Default::default()
        });
        r.devices[1].keyboard = None;
        let axis = |code, value| RawEvent {
            kind: EV_ABS,
            code,
            value,
            ..Default::default()
        };
        r.feed(
            1,
            &[axis(ABS_HAT0Y, -1), axis(ABS_Y, -100), axis(ABS_HAT0Y, 0)],
            now,
            &mut out,
        );
        assert_eq!(
            r.repeater.poll(now + Duration::from_secs(1)),
            Some(matte_ipc::Action::Up)
        );
        r.feed(1, &[axis(ABS_Y, 0)], now, &mut out);
        assert_eq!(r.repeater.timeout(now), None);
    }

    #[test]
    fn keyboard_modifiers_are_local_to_each_node() {
        let mut r = reader_with_two_keyboards();
        let now = Instant::now();
        let mut out = vec![];
        r.feed(
            0,
            &[
                key(KEY_LEFTSHIFT, 1),
                key(KEY_RIGHTSHIFT, 1),
                key(KEY_LEFTSHIFT, 0),
            ],
            now,
            &mut out,
        );
        r.feed(
            1,
            &[key(KEY_A, 1), syn(SYN_DROPPED), syn(SYN_REPORT)],
            now,
            &mut out,
        );
        r.feed(
            0,
            &[
                key(KEY_A, 1),
                syn(SYN_DROPPED),
                syn(SYN_REPORT),
                key(KEY_A, 1),
            ],
            now,
            &mut out,
        );
        assert_eq!(
            out.iter()
                .map(|ev| ev.keyboard.unwrap().shift)
                .collect::<Vec<_>>(),
            [false, true, false],
        );
    }

    #[test]
    fn dropped_events_keep_caps_lock_when_the_keyboard_has_no_led_state() {
        let mut r = reader_with_two_keyboards();
        let now = Instant::now();
        let mut out = vec![];
        r.feed(
            0,
            &[
                key(KEY_CAPSLOCK, 1),
                syn(SYN_DROPPED),
                syn(SYN_REPORT),
                key(KEY_A, 1),
            ],
            now,
            &mut out,
        );
        assert!(out[0].keyboard.unwrap().caps_lock);
    }

    #[test]
    fn recovers_held_shift_and_lock_state_from_evdev_bits() {
        let mut mods = Modifiers::default();
        mods.key(KEY_LEFTCTRL, true);
        let mut held = [0; KEY_MAX / 8 + 1];
        held[usize::from(KEY_RIGHTSHIFT) / 8] |= 1 << (KEY_RIGHTSHIFT % 8);
        mods.resync(Some(&held), Some(true));
        let key = mods.stroke("KEY_A");
        assert!(key.shift && key.caps_lock && !key.ctrl);
    }

    #[test]
    fn ctrl_and_alt_gr_are_tracked_across_both_ctrl_keys() {
        let mut mods = Modifiers::default();
        mods.key(KEY_LEFTCTRL, true);
        mods.key(KEY_RIGHTCTRL, true);
        mods.key(KEY_LEFTCTRL, false);
        assert!(mods.stroke("KEY_A").ctrl && !mods.stroke("KEY_A").alt_gr);
        mods.key(KEY_LEFTALT, true);
        assert!(mods.stroke("KEY_A").alt_gr);
        mods.key(KEY_RIGHTCTRL, false);
        assert!(!mods.stroke("KEY_A").alt_gr);
        mods.key(KEY_RIGHTALT, true);
        assert!(mods.stroke("KEY_A").alt_gr);
    }

    #[test]
    fn remote_and_gamepad_ok_navigate_even_when_a_keyboard_can_submit() {
        let mut r = reader_with_two_keyboards();
        r.devices[1].keyboard = None;
        let now = Instant::now();
        let mut out = vec![];
        r.feed(0, &[key(28, 1)], now, &mut out);
        r.feed(1, &[key(0x160, 1), key(28, 1)], now, &mut out);
        r.devices[1].pad = Some(Pad::default());
        r.feed(1, &[key(BTN_SOUTH, 1)], now, &mut out);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|ev| ev.action == Some(matte_ipc::Action::Ok)));
        assert!(out[0].submit);
        assert!(out[1..]
            .iter()
            .all(|ev| ev.keyboard.is_none() && !ev.submit));
    }

    #[test]
    fn the_device_list_is_reported_when_it_changes() {
        let mut r = reader_with_two_keyboards();
        let names = |list: Vec<InputDevice>| list.into_iter().map(|d| d.name).collect::<Vec<_>>();
        assert_eq!(
            r.take_devices_changed().map(names),
            Some(vec!["Keyboard 1".to_string(), "Keyboard 2".to_string()])
        );
        assert_eq!(r.take_devices_changed(), None, "reported once");
        r.remove(0);
        assert_eq!(
            r.take_devices_changed().map(names),
            Some(vec!["Keyboard 2".to_string()])
        );
    }

    #[test]
    fn raw_event_layout_matches_kernel() {
        assert_eq!(std::mem::size_of::<RawEvent>(), 24);
        assert_eq!(std::mem::size_of::<FfEffect>(), 48);
    }

    /// A reader with two DualSenses, as if just plugged in.
    fn reader_with_two_pads() -> EvdevReader {
        let mut r = reader_with_two_keyboards();
        let caps = crate::pad::tests::dualsense();
        for d in &mut r.devices {
            d.keyboard = None;
            d.info.kind = DeviceKind::Gamepad;
            d.pad = Some(Pad::default());
        }
        for i in 0..2 {
            let player = r.free_player();
            r.devices[i].gamepad = Some(Gamepad {
                inputs: PadInputs::new(
                    Layout::standard(&caps, Some("playstation")),
                    &caps,
                    HashMap::new(),
                ),
                player,
                effect: None,
                can_rumble: false,
                changed: false,
            });
        }
        r
    }

    fn abs(code: u16, value: i32) -> RawEvent {
        RawEvent {
            kind: EV_ABS,
            code,
            value,
            ..Default::default()
        }
    }

    #[test]
    fn controllers_states_are_given_once_asked_for() {
        let mut r = reader_with_two_pads();
        assert_eq!(
            r.pads().iter().map(|p| p.player).collect::<Vec<_>>(),
            [1, 2]
        );
        let mut out = vec![];
        // Cross navigates as before, and its state is kept but not given.
        r.feed(
            0,
            &[key(BTN_SOUTH, 1), syn(SYN_REPORT)],
            Instant::now(),
            &mut out,
        );
        assert_eq!(out[0].action, Some(Action::Ok));
        assert!(r.take_pads().is_empty());

        // Asked for: each controller's state a first time, then changes only.
        r.report_pads(true);
        let first = r.take_pads();
        assert_eq!(first.len(), 2);
        assert!(first[0].1.pressed(crate::PadButton::South));
        r.feed(1, &[abs(0x03, 255)], Instant::now(), &mut out);
        assert!(r.take_pads().is_empty(), "nothing until the packet ends");
        r.feed(1, &[syn(SYN_REPORT)], Instant::now(), &mut out);
        let pads = r.take_pads();
        assert_eq!(pads.len(), 1);
        assert_eq!(pads[0].0, 2);
        assert_eq!(pads[0].1.axis(crate::PadAxis::RightX), 32767);

        // Player 1 leaves: the next controller is player 1 again.
        r.remove(0);
        assert_eq!(r.free_player(), 1);
        // Neither node can rumble.
        assert!(r.rumble(2, 1000, 1000, Duration::ZERO).is_err());
    }

    #[test]
    fn every_name_in_shipped_keymap_is_known() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/keymaps");
        for file in ["evdev.toml", "gamepad.toml"] {
            let map = Keymap::load_from(&dir.join(file)).unwrap();
            assert_known_keys(map.keys.keys().filter(|key| key.parse::<usize>().is_err()));
        }
        for file in ["text.toml", "text-fr.toml", "text-de.toml"] {
            let map = matte_policy::TextMap::load_from(&dir.join(file)).unwrap();
            assert_known_keys(map.keys.keys());
        }
    }

    fn assert_known_keys<'a>(keys: impl Iterator<Item = &'a String>) {
        for key in keys {
            assert!(
                KEY_NAMES
                    .iter()
                    .any(|(_, name)| name.eq_ignore_ascii_case(key)),
                "unknown key {key}"
            );
        }
    }
}
