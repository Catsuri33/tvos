//! Input straight from evdev.
//!
//! No libinput, no udev: we open `/dev/input/event*` ourselves, keep only
//! devices that report remote-style keys, map key codes through the evdev
//! keymap policy and generate key repeat ourselves at the rate the design
//! system specifies (the kernel's autorepeat events are ignored).

mod evdev;
mod repeat;

pub use evdev::{key_name, EvdevReader};
pub use repeat::Repeater;

use tvos_ipc::Action;

/// One logical input event delivered to the UI. A key can be a remote
/// action, type a character, or both (Space is play/pause and a space);
/// which one counts depends on what's on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputEvent {
    pub action: Option<Action>,
    /// What the key types into a text field (policy/keymaps/text.toml).
    pub text: Option<char>,
    /// Backspace: erases in a text field (it is also Back elsewhere).
    pub erase: bool,
    /// Enter on a keyboard: confirms a text field.
    pub submit: bool,
    /// `true` for synthesized repeats while a key is held.
    pub repeat: bool,
}
