//! The game controllers in full (permission `input.gamepad`, decision
//! 0065): each controller the app gets is drawn as it moves, and its
//! motors run from its triggers.
//!
//! - `Event::PadAdded` / `Event::PadRemoved`: the controllers come and go,
//!   and all of them leave when the app leaves the screen.
//! - `Event::Pad`: the buttons held (bits of `matte_sdk::buttons`) and the
//!   six axes (`matte_sdk::axes`), a first time and at every change.
//! - `App::rumble`: the left trigger drives the strong (low-frequency)
//!   motor, the right trigger the weak one; OK on the remote rumbles every
//!   controller for half a second.
//!
//! The controllers send no actions meanwhile: the remote still does (Back
//! leaves), and Guide held a second goes Home.
//!
//! The keyboards, mice and touchpads (permissions `input.keyboard`,
//! `input.mouse`, decision 0069): play/pause (Space on a keyboard) captures
//! them with `App::capture_input`; then every key comes as `Event::Key`
//! and the pointer as `Event::Pointer`, drawn below, until Esc lets them go
//! (the app's choice) or Ctrl+Alt+Esc goes Home (the system's way out).

mod platform;

slint::include_modules!();

use matte_sdk::{axes, buttons, pointer, Event};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;

/// The buttons in the order the UI's `held` reads them.
const BUTTONS: [u32; 17] = [
    buttons::SOUTH,
    buttons::EAST,
    buttons::WEST,
    buttons::NORTH,
    buttons::LEFT_SHOULDER,
    buttons::RIGHT_SHOULDER,
    buttons::LEFT_TRIGGER,
    buttons::RIGHT_TRIGGER,
    buttons::BACK,
    buttons::START,
    buttons::LEFT_STICK,
    buttons::RIGHT_STICK,
    buttons::UP,
    buttons::DOWN,
    buttons::LEFT,
    buttons::RIGHT,
    buttons::GUIDE,
];

/// Steps between still and full for a trigger's motor: a call to
/// `rumble` per step, not per move of the trigger.
const STEPS: u32 = 8;

struct Pad {
    id: u64,
    /// The motor speeds last asked for, from the triggers.
    motors: (u16, u16),
}

fn stick(v: i16) -> f32 {
    (v as f32 / 32768.0).clamp(-1.0, 1.0)
}

fn trigger(v: i16) -> f32 {
    (v.max(0) as f32 / 32767.0).min(1.0)
}

/// A trigger's position as a motor speed, in `STEPS` steps.
fn motor(v: i16) -> u16 {
    let step = v.max(0) as u32 * STEPS / 32768;
    (step * 65535 / (STEPS - 1)) as u16
}

/// Capture the keyboards and mice, or let them go.
fn capture(app: &matte_sdk::App, ui: &PadsWindow, on: bool) {
    eprintln!("keys: capture {on}");
    if let Err(e) = app.capture_input(on, on) {
        eprintln!("keys: capture: {e}");
    }
    ui.set_capturing(on);
}

fn main() {
    let app = Box::leak(Box::new(
        matte_sdk::App::connect().expect("started by Matte in its sandbox"),
    ));
    platform::install(app);

    let ui = PadsWindow::new().unwrap();
    let views = Rc::new(VecModel::<PadView>::default());
    ui.set_pads(ModelRc::from(views.clone()));
    let mut pads: Vec<Pad> = Vec::new();
    // The pointer, moved from the middle of the screen.
    let mut at = (960i32, 640i32);

    let weak = ui.as_weak();
    platform::on_event(move |event| {
        let app = platform::app();
        let Some(ui) = weak.upgrade() else { return };
        match event {
            Event::PadAdded { pad, name, player, rumble } => {
                eprintln!("gamepad: pad {pad} added: {name} (player {player}{})",
                          if rumble { ", rumbles" } else { "" });
                if let Some(i) = pads.iter().position(|p| p.id == pad) {
                    pads.remove(i);
                    views.remove(i);
                }
                // In player order: the first connected comes first.
                let at = (0..views.row_count())
                    .find(|&i| views.row_data(i).is_some_and(|v| v.player > player as i32))
                    .unwrap_or(views.row_count());
                pads.insert(at, Pad { id: pad, motors: (0, 0) });
                views.insert(at, PadView {
                    name: name.into(),
                    player: player.into(),
                    rumble,
                    held: ModelRc::new(VecModel::from(vec![false; BUTTONS.len()])),
                    ..Default::default()
                });
            }
            Event::PadRemoved(pad) => {
                eprintln!("gamepad: pad {pad} removed");
                if let Some(i) = pads.iter().position(|p| p.id == pad) {
                    pads.remove(i);
                    views.remove(i);
                }
            }
            Event::Pad { pad, buttons, axes: a } => {
                let Some(i) = pads.iter().position(|p| p.id == pad) else { return };
                let Some(mut v) = views.row_data(i) else { return };
                v.held = ModelRc::new(VecModel::from(
                    BUTTONS.iter().map(|&b| buttons & b != 0).collect::<Vec<_>>(),
                ));
                v.lx = stick(a[axes::LEFT_X]);
                v.ly = stick(a[axes::LEFT_Y]);
                v.rx = stick(a[axes::RIGHT_X]);
                v.ry = stick(a[axes::RIGHT_Y]);
                v.lt = trigger(a[axes::LEFT_TRIGGER]);
                v.rt = trigger(a[axes::RIGHT_TRIGGER]);
                let rumble = v.rumble;
                views.set_row_data(i, v);
                let motors = (motor(a[axes::LEFT_TRIGGER]), motor(a[axes::RIGHT_TRIGGER]));
                if rumble && motors != pads[i].motors {
                    pads[i].motors = motors;
                    eprintln!("gamepad: pad {pad} motors {} {}", motors.0, motors.1);
                    // Until the next call: the trigger is still held.
                    if let Err(e) = app.rumble(pad, motors.0, motors.1, 0) {
                        eprintln!("gamepad: rumble: {e}");
                    }
                }
            }
            Event::Key { code, pressed } => {
                eprintln!("keys: {code} {}", if pressed { "down" } else { "up" });
                ui.set_last_key(format!("Key {code} {}", if pressed { "down" } else { "up" }).into());
                // KEY_ESC: this app lets them go.
                if code == 1 && pressed {
                    capture(app, &ui, false);
                }
            }
            Event::Pointer { dx, dy, buttons: b, wheel, hwheel } => {
                eprintln!("pointer: {dx} {dy} buttons {b} wheel {wheel} {hwheel}");
                at = ((at.0 + dx).clamp(0, 1919), (at.1 + dy).clamp(0, 1079));
                ui.set_pointer_x(at.0 as f32);
                ui.set_pointer_y(at.1 as f32);
                let names = [(pointer::LEFT, "left"), (pointer::RIGHT, "right"), (pointer::MIDDLE, "middle"), (pointer::SIDE, "back"), (pointer::EXTRA, "forward")];
                let held: Vec<&str> = names.iter().filter(|(bit, _)| b & bit != 0).map(|(_, n)| *n).collect();
                ui.set_pointer_buttons(held.join(" + ").into());
                if wheel != 0 || hwheel != 0 {
                    ui.set_last_key(format!("Wheel {wheel} · {hwheel}").into());
                }
            }
            Event::Action(a) => match a.as_str() {
                "play-pause" => capture(app, &ui, true),
                "ok" => {
                    for p in &pads {
                        eprintln!("gamepad: pad {} rumbles for 500 ms", p.id);
                        if let Err(e) = app.rumble(p.id, u16::MAX, u16::MAX, 500) {
                            eprintln!("gamepad: rumble: {e}");
                        }
                    }
                }
                "back" => {
                    let _ = app.request_quit();
                }
                _ => {}
            },
            _ => {}
        }
    });
    ui.run().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trigger_turns_a_motor_in_steps() {
        assert_eq!(motor(0), 0);
        assert_eq!(motor(-5), 0);
        assert_eq!(motor(4095), 0);
        assert_eq!(motor(4096), 65535 / 7);
        assert_eq!(motor(32767), 65535);
    }
}
