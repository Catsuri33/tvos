use crate::{InputEvent, Repeater};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tvos_policy::{Keymap, TextMap};

const EV_SYN: u16 = 0x00;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const KEY_UP: usize = 103;
const KEY_ENTER: usize = 28;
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
    ((2 as libc::c_ulong) << 30) | ((size as libc::c_ulong) << 16) | ((b'E' as libc::c_ulong) << 8) | nr as libc::c_ulong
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

/// What an input device is, from the keys it declares. Anything else
/// (mice, touchpads, lid switches, power buttons' own nodes) is ignored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Remotes and keyboards: arrows and Enter.
    Keys,
    /// Game controllers: face buttons, D-pad as buttons, a hat or a stick.
    Pad,
}

fn kind(f: &File) -> Option<Kind> {
    let mut bits = [0u8; KEY_MAX / 8 + 1];
    // EVIOCGBIT(EV_KEY, len)
    let r = unsafe { libc::ioctl(f.as_raw_fd(), ioc_read(0x20 + EV_KEY as u8, bits.len()), bits.as_mut_ptr()) };
    if r < 0 {
        return None;
    }
    let has = |code: usize| bits[code / 8] & (1 << (code % 8)) != 0;
    if has(KEY_UP) && has(KEY_ENTER) {
        Some(Kind::Keys)
    } else if has(BTN_SOUTH as usize) || has(BTN_TRIGGER as usize) || has(BTN_DPAD_UP as usize) {
        Some(Kind::Pad)
    } else {
        None
    }
}

/// An axis' range (EVIOCGABS), or None if the device has no such axis.
fn abs_range(f: &File, axis: u16) -> Option<(i32, i32)> {
    // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution.
    let mut info = [0i32; 6];
    let r = unsafe { libc::ioctl(f.as_raw_fd(), ioc_read(0x40 + axis as u8, std::mem::size_of_val(&info)), info.as_mut_ptr()) };
    (r >= 0 && info[2] > info[1]).then_some((info[1], info[2]))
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
                let Some((min, max)) = self.stick[i] else { return vec![] };
                // -1..1 from the centre. Pressed past 60%, released under
                // 30%: a stick resting near the threshold doesn't chatter.
                let v = (2.0 * (value - min) as f32 / (max - min) as f32) - 1.0;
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
    file: File,
    pad: Option<Pad>,
    /// The kernel dropped events (SYN_DROPPED): ignore the rest of that
    /// packet, up to the next SYN_REPORT.
    dropping: bool,
}

/// How often /dev/input is read again anyway: every 2 s without inotify,
/// rarely with it (a missed event can't hide a device for long).
const RESCAN_POLLING: Duration = Duration::from_secs(2);
const RESCAN_WATCHED: Duration = Duration::from_secs(30);

/// inotify on the input directory: a new device is seen at once, not at
/// the next rescan.
struct DirWatch(OwnedFd);

impl DirWatch {
    fn new(dir: &Path) -> Option<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
        // ATTRIB: devtmpfs creates the node, then its mode may change.
        let mask = libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE | libc::IN_MOVED_TO;
        (unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), mask) } >= 0).then_some(Self(fd))
    }

    /// Read every pending event; were there any?
    fn drain(&self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        while unsafe { libc::read(self.0.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) } > 0 {
            any = true;
        }
        any
    }
}

/// Reads every remote, keyboard and game controller under a directory.
pub struct EvdevReader {
    dir: PathBuf,
    keymap: Keymap,
    devices: Vec<Device>,
    /// Nodes that aren't remotes, keyboards or controllers, with their
    /// inode: a node recreated for another device has a new one.
    ignored: Vec<(PathBuf, u64)>,
    repeater: Repeater,
    /// The device whose key the repeater repeats: when it goes away or
    /// loses events, the key is let go of (its release may never come).
    repeat_from: Option<u64>,
    next_id: u64,
    last_scan: Option<Instant>,
    watch: Option<DirWatch>,
    text: Option<TextMap>,
    shift: bool,
}

impl EvdevReader {
    pub fn new(dir: impl AsRef<Path>, keymap: Keymap) -> Self {
        let (delay, rate) = keymap.repeat.as_ref().map(|r| (r.delay_ms, r.rate_hz)).unwrap_or((400, 8));
        Self {
            dir: dir.as_ref().into(),
            keymap,
            devices: Vec::new(),
            ignored: Vec::new(),
            repeater: Repeater::new(delay, rate),
            repeat_from: None,
            next_id: 0,
            last_scan: None,
            watch: DirWatch::new(dir.as_ref()),
            text: None,
            shift: false,
        }
    }

    /// Also report the characters keys type (keyboards, for text fields).
    pub fn with_text(mut self, text: TextMap) -> Self {
        self.text = Some(text);
        self
    }

    /// Pick up devices plugged in since the last scan. Cheap; called when
    /// inotify says the directory changed, and every so often anyway.
    fn rescan(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        use std::os::unix::fs::MetadataExt;
        let ino = |p: &Path| std::fs::metadata(p).map(|m| m.ino()).ok();
        // A node that went away (a mouse unplugged) frees its name: the
        // next device given it must be looked at, not skipped.
        self.ignored.retain(|(p, i)| ino(p) == Some(*i));
        for e in entries.flatten() {
            let path = e.path();
            let is_event = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event"));
            if !is_event || self.devices.iter().any(|d| d.path == path) || self.ignored.iter().any(|(p, _)| *p == path) {
                continue;
            }
            let opened = std::fs::OpenOptions::new().read(true).custom_flags_nonblock().open(&path);
            match opened.map(|f| (kind(&f), f)) {
                Ok((Some(k), file)) => {
                    log::info!("input: using {} ({}, {k:?})", path.display(), device_name(&file));
                    let pad = (k == Kind::Pad).then(|| Pad {
                        stick: [abs_range(&file, ABS_X), abs_range(&file, ABS_Y)],
                        ..Default::default()
                    });
                    self.next_id += 1;
                    self.devices.push(Device { id: self.next_id, path, file, pad, dropping: false });
                }
                Ok((None, file)) => {
                    log::debug!("input: ignoring {} ({})", path.display(), device_name(&file));
                    if let Some(i) = ino(&path) {
                        self.ignored.push((path, i));
                    }
                }
                Err(e) => log::debug!("input: cannot open {}: {e}", path.display()),
            }
        }
    }

    /// Block until at least one event is available, then return the batch.
    pub fn next_events(&mut self) -> Vec<InputEvent> {
        loop {
            let now = Instant::now();
            let every = if self.watch.is_some() { RESCAN_WATCHED } else { RESCAN_POLLING };
            if self.last_scan.is_none_or(|t| now.duration_since(t) > every) {
                self.rescan();
                self.last_scan = Some(now);
            }
            let timeout = self.repeater.timeout(now).unwrap_or(every).min(every);
            let mut fds: Vec<libc::pollfd> = self
                .devices
                .iter()
                .map(|d| libc::pollfd { fd: d.file.as_raw_fd(), events: libc::POLLIN, revents: 0 })
                .collect();
            // The directory watch goes last.
            if let Some(w) = &self.watch {
                fds.push(libc::pollfd { fd: w.0.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout.as_millis() as i32) };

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
                    std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, std::mem::size_of_val(&buf))
                };
                match (&self.devices[i].file).read(bytes) {
                    Ok(n) => self.feed(i, &buf[..n / std::mem::size_of::<RawEvent>()], &mut out),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => dead.push(i),
                }
            }
            for i in dead.into_iter().rev() {
                self.remove(i);
            }
            if self.watch.as_ref().is_some_and(|w| w.drain()) {
                self.rescan();
                self.last_scan = Some(Instant::now());
            }
            if let Some(action) = self.repeater.poll(Instant::now()) {
                out.push(InputEvent { action: Some(action), repeat: true, ..Default::default() });
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    /// Events read from device `i`.
    fn feed(&mut self, i: usize, events: &[RawEvent], out: &mut Vec<InputEvent>) {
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
                }
                continue;
            }
            if ev.kind == EV_ABS {
                let keys = match &mut dev.pad {
                    Some(pad) => pad.axis(ev.code, ev.value),
                    None => vec![],
                };
                for (code, value) in keys {
                    self.handle(id, &RawEvent { kind: EV_KEY, code, value, ..*ev }, out);
                }
            } else {
                self.handle(id, ev, out);
            }
        }
    }

    /// Device `i` went away (unplugged, or an error reading it).
    fn remove(&mut self, i: usize) {
        let d = self.devices.remove(i);
        log::info!("input: {} went away", d.path.display());
        self.let_go(d.id);
    }

    /// Stop repeating a key held on this device, and forget Shift.
    fn let_go(&mut self, id: u64) {
        if self.repeat_from == Some(id) {
            self.repeater.release_all();
            self.repeat_from = None;
        }
        self.shift = false;
    }

    fn handle(&mut self, device: u64, ev: &RawEvent, out: &mut Vec<InputEvent>) {
        if ev.kind != EV_KEY {
            return;
        }
        let Some(name) = key_name(ev.code) else { return };
        if matches!(name, "KEY_LEFTSHIFT" | "KEY_RIGHTSHIFT") {
            self.shift = ev.value != 0;
            return;
        }
        let action = self.keymap.lookup(name);
        match ev.value {
            1 => {
                if let Some(a) = action {
                    self.repeater.press(a, Instant::now());
                    self.repeat_from = Some(device);
                }
                let e = InputEvent {
                    action,
                    text: self.text.as_ref().and_then(|t| t.lookup(name, self.shift)),
                    erase: name == "KEY_BACKSPACE",
                    submit: matches!(name, "KEY_ENTER" | "KEY_KPENTER"),
                    repeat: false,
                };
                if e.action.is_some() || e.text.is_some() || e.erase {
                    out.push(e);
                }
            }
            0 => {
                if let Some(a) = action {
                    self.repeater.release(a);
                }
            }
            _ => {} // kernel autorepeat: ignored, we repeat ourselves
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
    fn stick_and_hat_become_dpad_presses() {
        let mut pad = Pad { stick: [Some((-32768, 32767)), Some((-32768, 32767))], ..Default::default() };
        // Stick pushed right past 60%, wobbling, then back to the centre.
        assert_eq!(pad.axis(ABS_X, 25000), vec![(BTN_DPAD_RIGHT, 1)]);
        assert_eq!(pad.axis(ABS_X, 15000), vec![]); // between 30% and 60%: held
        assert_eq!(pad.axis(ABS_X, 2000), vec![(BTN_DPAD_RIGHT, 0)]);
        // Straight from right to left releases right first.
        pad.axis(ABS_X, 30000);
        assert_eq!(pad.axis(ABS_X, -30000), vec![(BTN_DPAD_RIGHT, 0), (BTN_DPAD_LEFT, 1)]);
        // Hat: -1 is up.
        assert_eq!(pad.axis(ABS_HAT0Y, -1), vec![(BTN_DPAD_UP, 1)]);
        assert_eq!(pad.axis(ABS_HAT0Y, 0), vec![(BTN_DPAD_UP, 0)]);
        // A controller without a stick ignores stick axes.
        assert_eq!(Pad::default().axis(ABS_Y, 30000), vec![]);
    }

    fn reader_with_one_device() -> EvdevReader {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/keymaps/evdev.toml");
        let mut r = EvdevReader::new("/nonexistent", Keymap::load_from(&path).unwrap());
        for id in [1, 2] {
            let file = File::open("/dev/null").unwrap();
            r.devices.push(Device { id, path: format!("/dev/input/event{id}").into(), file, pad: None, dropping: false });
        }
        r
    }

    fn key(code: u16, value: i32) -> RawEvent {
        RawEvent { kind: EV_KEY, code, value, ..Default::default() }
    }

    fn syn(code: u16) -> RawEvent {
        RawEvent { kind: EV_SYN, code, ..Default::default() }
    }

    #[test]
    fn unplugging_a_held_key_stops_its_repeat() {
        let mut r = reader_with_one_device();
        let mut out = vec![];
        r.feed(0, &[key(KEY_UP as u16, 1), syn(SYN_REPORT)], &mut out);
        assert_eq!(out[0].action, Some(tvos_ipc::Action::Up));
        assert!(r.repeater.timeout(Instant::now()).is_some(), "Up repeats while held");
        // Another device going away changes nothing.
        r.remove(1);
        assert!(r.repeater.timeout(Instant::now()).is_some());
        // The keyboard holding Up is unplugged: no release will ever come.
        r.remove(0);
        assert_eq!(r.repeater.timeout(Instant::now()), None);
        assert_eq!(r.repeater.poll(Instant::now() + Duration::from_secs(5)), None);
    }

    #[test]
    fn dropped_events_release_held_keys() {
        let mut r = reader_with_one_device();
        let mut out = vec![];
        r.feed(0, &[key(KEY_UP as u16, 1), syn(SYN_REPORT)], &mut out);
        // The release was among the events the kernel dropped.
        r.feed(0, &[syn(SYN_DROPPED), key(KEY_UP as u16, 1), syn(SYN_REPORT)], &mut out);
        assert_eq!(r.repeater.timeout(Instant::now()), None, "nothing repeats after SYN_DROPPED");
        assert_eq!(out.len(), 1, "the rest of the dropped packet is ignored");
        // Keys count again after the SYN_REPORT.
        r.feed(0, &[key(KEY_UP as u16, 0), key(KEY_UP as u16, 1), syn(SYN_REPORT)], &mut out);
        assert_eq!(out.len(), 2);
        assert!(r.repeater.timeout(Instant::now()).is_some());
    }

    #[test]
    fn raw_event_layout_matches_kernel() {
        assert_eq!(std::mem::size_of::<RawEvent>(), 24);
    }

    #[test]
    fn every_name_in_shipped_keymap_is_known() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy/keymaps/evdev.toml");
        let km = Keymap::load_from(&path).unwrap();
        for k in km.keys.keys() {
            assert!(
                KEY_NAMES.iter().any(|(_, n)| n.eq_ignore_ascii_case(k)),
                "keymap refers to {k}, which input does not know"
            );
        }
    }
}
