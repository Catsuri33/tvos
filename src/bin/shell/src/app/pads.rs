//! Game controllers for the app on screen (decision 0065): an app with the
//! `input.gamepad` permission gets every button and axis, and makes them
//! rumble, while it is on screen. The controllers no longer move the focus
//! then: only Guide held a second leaves for Home.

use super::*;
use matte_input::{PadControl, PadInfo, PadState};
use std::sync::Arc;

/// How long Guide is held, in an app that has the controllers, to go Home.
pub(super) const GUIDE_HOLD: Duration = Duration::from_secs(1);

/// The shell's side of the controllers.
#[derive(Default)]
pub(super) struct Pads {
    /// Asks the input thread (`None`: no evdev, the desktop or a test).
    pub control: Option<Arc<PadControl>>,
    /// The controllers connected.
    pub list: Vec<PadInfo>,
    /// The run of the app that has them.
    pub owner: Option<u64>,
    /// Guide went down on a controller the app has.
    pub guide_since: Option<Instant>,
}

impl Shell {
    pub fn set_pad_control(&mut self, control: Arc<PadControl>) {
        self.pads.control = Some(control);
    }

    /// The run that should have the controllers: the app on screen, if it
    /// has the permission.
    fn pads_wanted_by(&self) -> Option<u64> {
        let r = self.apps.running.last()?;
        let on_screen = self.nav.screen == Screen::App && !self.asleep && !r.stopping;
        let allowed = self.apps.registry.get(&r.id).is_some_and(|e| e.gamepads);
        (on_screen && allowed).then_some(r.generation)
    }

    fn pad_added(info: &PadInfo) -> AppEvent {
        AppEvent::PadAdded {
            pad: info.id,
            name: info.name.clone(),
            player: info.player,
            rumble: info.rumble,
        }
    }

    /// Give the controllers to the app on screen, or take them back
    /// (called on every sync).
    pub(super) fn sync_pads(&mut self) {
        let owner = self.pads_wanted_by();
        if owner == self.pads.owner {
            return;
        }
        if let Some(old) = self.pads.owner.take() {
            if let Some(r) = self.running(old) {
                for p in &self.pads.list {
                    r.send(&AppEvent::PadRemoved { pad: p.id });
                }
            }
            // What it left rumbling stops.
            if let Some(c) = &self.pads.control {
                for p in self.pads.list.iter().filter(|p| p.rumble) {
                    c.rumble(p.id, 0, 0, Duration::ZERO);
                }
            }
            self.pads.guide_since = None;
        }
        if let Some(new) = owner {
            if let Some(r) = self.running(new) {
                for p in &self.pads.list {
                    r.send(&Self::pad_added(p));
                }
            }
            log::info!(
                "input: the controllers are the app's ({} connected)",
                self.pads.list.len()
            );
        }
        self.pads.owner = owner;
        if let Some(c) = &self.pads.control {
            // On: each controller's state comes a first time.
            c.report(owner.is_some());
        }
    }

    /// The controllers connected changed.
    pub(super) fn pads_changed(&mut self, list: Vec<PadInfo>) {
        if let Some(r) = self.pads.owner.and_then(|g| self.running(g)) {
            for p in self
                .pads
                .list
                .iter()
                .filter(|p| !list.iter().any(|n| n.id == p.id))
            {
                r.send(&AppEvent::PadRemoved { pad: p.id });
            }
            for p in list
                .iter()
                .filter(|n| !self.pads.list.iter().any(|p| p.id == n.id))
            {
                r.send(&Self::pad_added(p));
            }
        }
        self.pads.list = list;
    }

    /// Controllers' states, to the app that has them.
    pub(super) fn pad_states(&mut self, states: Vec<(u64, PadState)>) {
        let Some(r) = self.pads.owner.and_then(|g| self.running(g)) else {
            return;
        };
        for (pad, s) in states {
            r.send(&AppEvent::Pad {
                pad,
                buttons: s.buttons,
                axes: s.axes,
            });
        }
    }

    /// An app asks for rumble: only the one that has the controllers.
    pub(super) fn pad_rumble(
        &mut self,
        generation: u64,
        pad: u64,
        strong: u16,
        weak: u16,
        ms: u32,
    ) {
        if self.pads.owner != Some(generation) {
            return;
        }
        if let Some(c) = &self.pads.control {
            c.rumble(pad, strong, weak, Duration::from_millis(ms.into()));
        }
    }

    /// A controller's navigation event: true if the app's (the shell drops
    /// it). Guide is watched for a hold.
    pub(super) fn pad_input(&mut self, ev: &matte_input::InputEvent) -> bool {
        let taken = self.pads.input(ev, Instant::now());
        if self.pads.guide_since.is_some() {
            self.arm_tick();
        }
        taken
    }

    /// Guide held long enough: Home (from `tick`).
    pub(super) fn pad_guide_check(&mut self, now: Instant) -> bool {
        if !self.pads.guide_due(now) {
            return false;
        }
        self.last_input = now;
        self.action(Action::Home);
        true
    }
}

impl Pads {
    /// A controller's navigation event, while an app may have the
    /// controllers: true if it is the app's. Guide going down starts the
    /// hold, going up ends it.
    fn input(&mut self, ev: &matte_input::InputEvent, now: Instant) -> bool {
        if !ev.pad || self.owner.is_none() {
            return false;
        }
        if ev.action == Some(Action::Home) && !ev.repeat {
            self.guide_since = (!ev.release).then_some(now);
        }
        true
    }

    /// Guide has been held long enough: the hold is over.
    fn guide_due(&mut self, now: Instant) -> bool {
        let due = self
            .guide_since
            .is_some_and(|t| now.duration_since(t) >= GUIDE_HOLD);
        if due {
            self.guide_since = None;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matte_input::InputEvent;

    fn pad(action: Action, release: bool) -> InputEvent {
        InputEvent {
            action: Some(action),
            release,
            pad: true,
            ..Default::default()
        }
    }

    #[test]
    fn an_app_with_the_controllers_gets_their_buttons_and_guide_held_goes_home() {
        let t = Instant::now();
        let mut p = Pads::default();
        // Nobody has them: controllers navigate.
        assert!(!p.input(&pad(Action::Ok, false), t));
        p.owner = Some(4);
        // The app has them: the shell drops their navigation...
        assert!(p.input(&pad(Action::Ok, false), t));
        assert!(p.input(&pad(Action::Left, false), t));
        // ...but not the remote's or a keyboard's.
        let remote = InputEvent {
            action: Some(Action::Ok),
            ..Default::default()
        };
        assert!(!p.input(&remote, t));
        // Guide pressed and let go: the app's alone.
        assert!(p.input(&pad(Action::Home, false), t));
        assert!(p.input(&pad(Action::Home, true), t + Duration::from_millis(300)));
        assert!(!p.guide_due(t + GUIDE_HOLD));
        // Held a second: Home, once.
        p.input(&pad(Action::Home, false), t);
        assert!(!p.guide_due(t + Duration::from_millis(900)));
        assert!(p.guide_due(t + GUIDE_HOLD));
        assert!(!p.guide_due(t + GUIDE_HOLD * 2));
    }
}
