//! Keyboards, mice and touchpads for the app on screen (decision 0069): an
//! app with `input.keyboard` or `input.mouse` captures them with
//! `CaptureInput`, and while it is on screen it gets every key as it is
//! and the pointer's motion. The keyboards make no actions then, but the
//! way out: KEY_HOMEPAGE or Ctrl+Alt+Esc go Home (the input thread turns
//! them into Home). The shell takes them back when the app leaves the
//! screen, and what the app held is released for it.
//!
//! Keys are never logged: they may be a password typed into a game.

use super::*;
use matte_input::{Pointer, RawKey};

/// The shell's side of the keyboards and mice.
#[derive(Default)]
pub(super) struct Capture {
    /// What a run asked last: its generation, the keyboards, the mice.
    asked: Option<(u64, bool, bool)>,
    /// The run that has the keyboards, the mice, now.
    keyboard: Option<u64>,
    mouse: Option<u64>,
    /// What it holds, released for it when it loses them.
    held_keys: Vec<u16>,
    held_buttons: u32,
}

impl Capture {
    /// Who should have the keyboards and the mice, given the app on screen
    /// (its run, and whether it has `input.keyboard`, `input.mouse`): it,
    /// for what it asked and is allowed.
    fn wanted(&self, on_screen: Option<(u64, bool, bool)>) -> (Option<u64>, Option<u64>) {
        match (on_screen, self.asked) {
            (Some((run, may_keys, may_mouse)), Some((asker, keys, mouse))) if run == asker => (
                (keys && may_keys).then_some(run),
                (mouse && may_mouse).then_some(run),
            ),
            _ => (None, None),
        }
    }

    /// The keys and pointer motion for the owners, and what they hold.
    fn take(&mut self, keys: Vec<RawKey>, pointer: Vec<Pointer>) -> Vec<AppEvent> {
        let mut out = Vec::new();
        if self.keyboard.is_some() {
            for k in keys {
                self.held_keys.retain(|&c| c != k.code);
                if k.pressed {
                    self.held_keys.push(k.code);
                }
                out.push(AppEvent::Key {
                    code: k.code,
                    pressed: k.pressed,
                });
            }
        }
        if self.mouse.is_some() {
            for p in pointer {
                self.held_buttons = p.buttons;
                out.push(AppEvent::Pointer {
                    dx: p.dx,
                    dy: p.dy,
                    buttons: p.buttons,
                    wheel: p.wheel,
                    hwheel: p.hwheel,
                });
            }
        }
        out
    }

    /// The keyboards (`keyboard`) or the mice go: releases for what was
    /// held.
    fn let_go(&mut self, keyboard: bool, mouse: bool) -> Vec<AppEvent> {
        let mut out = Vec::new();
        if keyboard {
            out.extend(self.held_keys.drain(..).map(|code| AppEvent::Key {
                code,
                pressed: false,
            }));
        }
        if mouse && std::mem::take(&mut self.held_buttons) != 0 {
            out.push(AppEvent::Pointer {
                dx: 0,
                dy: 0,
                buttons: 0,
                wheel: 0,
                hwheel: 0,
            });
        }
        out
    }
}

impl Shell {
    /// `org.matte.ui.v1.CaptureInput` from the app of run `generation`.
    pub(super) fn capture_asked(&mut self, generation: u64, keyboard: bool, mouse: bool) {
        self.capture.asked = Some((generation, keyboard, mouse));
        self.sync_capture();
    }

    /// The runs that should have the keyboards and the mice: the app on
    /// screen, if it asked and has the permission.
    fn capture_wanted(&self) -> (Option<u64>, Option<u64>) {
        let on_screen = self.apps.running.last().and_then(|r| {
            let shown = self.nav.screen == Screen::App && !self.asleep && !r.stopping;
            let e = self.apps.registry.get(&r.id)?;
            shown.then_some((r.generation, e.keyboard, e.mouse))
        });
        self.capture.wanted(on_screen)
    }

    /// Give the keyboards and mice to the app on screen that captures
    /// them, or take them back (called on every sync).
    pub(super) fn sync_capture(&mut self) {
        let (keyboard, mouse) = self.capture_wanted();
        if (keyboard, mouse) == (self.capture.keyboard, self.capture.mouse) {
            return;
        }
        // Who loses something gets its releases first.
        for (old, lost_keys, lost_mouse) in [
            (
                self.capture.keyboard,
                keyboard != self.capture.keyboard,
                false,
            ),
            (self.capture.mouse, false, mouse != self.capture.mouse),
        ] {
            let Some(old) = old else { continue };
            let releases = self.capture.let_go(lost_keys, lost_mouse);
            if let Some(r) = self.running(old) {
                for e in &releases {
                    r.send(e);
                }
            }
        }
        if (keyboard, mouse) != (None, None) {
            log::info!(
                "input: the app captures {}",
                match (keyboard.is_some(), mouse.is_some()) {
                    (true, true) => "the keyboards, mice and touchpads",
                    (true, false) => "the keyboards",
                    _ => "the mice and touchpads",
                }
            );
        } else {
            log::info!("input: the keyboards, mice and touchpads are the system's again");
        }
        self.capture.keyboard = keyboard;
        self.capture.mouse = mouse;
        if let Some(c) = &self.pads.control {
            c.capture(keyboard.is_some(), mouse.is_some());
        }
    }

    /// Keys and pointer motion the input thread captured, to their app.
    pub(super) fn raw_input(&mut self, keys: Vec<RawKey>, pointer: Vec<Pointer>) {
        // Playing with the keyboard or mouse isn't idling.
        self.last_input = Instant::now();
        let owner = self.capture.keyboard.or(self.capture.mouse);
        let events = self.capture.take(keys, pointer);
        if let Some(r) = owner.and_then(|g| self.running(g)) {
            for e in &events {
                r.send(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_half_needs_its_permission_and_the_screen() {
        let c = Capture {
            asked: Some((7, true, true)),
            ..Default::default()
        };
        // Only input.mouse: no keys, whatever it asks.
        assert_eq!(c.wanted(Some((7, false, true))), (None, Some(7)));
        assert_eq!(c.wanted(Some((7, true, true))), (Some(7), Some(7)));
        // Off screen, or another run on screen: nothing.
        assert_eq!(c.wanted(None), (None, None));
        assert_eq!(c.wanted(Some((8, true, true))), (None, None));
        // Asked for nothing.
        let c = Capture {
            asked: Some((7, false, false)),
            ..Default::default()
        };
        assert_eq!(c.wanted(Some((7, true, true))), (None, None));
    }

    #[test]
    fn what_is_held_is_released_when_the_capture_ends() {
        let mut c = Capture {
            keyboard: Some(1),
            mouse: Some(1),
            ..Default::default()
        };
        let key = |code, pressed| RawKey {
            device: 1,
            code,
            pressed,
        };
        let left = matte_input::pointer_buttons::LEFT;
        let sent = c.take(
            vec![key(42, true), key(30, true), key(30, false)],
            vec![Pointer {
                dx: 2,
                buttons: left,
                ..Default::default()
            }],
        );
        assert_eq!(sent.len(), 4);
        assert_eq!(
            c.let_go(true, true),
            [
                AppEvent::Key {
                    code: 42,
                    pressed: false
                },
                AppEvent::Pointer {
                    dx: 0,
                    dy: 0,
                    buttons: 0,
                    wheel: 0,
                    hwheel: 0
                },
            ]
        );
        // Not captured: nothing goes.
        let mut c = Capture::default();
        assert!(c
            .take(vec![key(30, true)], vec![Pointer::default()])
            .is_empty());
    }
}
