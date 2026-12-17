//! The debug bridge (decision 0065, development builds): a computer asks
//! for a root shell, the viewer allows it here or not.
//!
//! bridged says who asks (`BridgeStatus::asking`); the shell opens its
//! dialog over whatever is on screen (after "Keep this refresh rate?",
//! which can't wait) and sends the answer back. A shell that starts is
//! told in a toast, kept in the notifications: nobody gets root on the
//! box unseen.

use super::*;

#[derive(Default)]
pub(super) struct BridgeView {
    pub status: Option<BridgeStatus>,
    /// The request the dialog was last opened for (its id), and whether
    /// it was answered.
    shown: Option<u64>,
    answered: bool,
}

impl BridgeView {
    fn asking(&self) -> Option<u64> {
        self.status.as_ref()?.asking.as_ref().map(|a| a.id)
    }
}

impl Shell {
    pub(super) fn bridge_changed(&mut self, status: Option<BridgeStatus>) {
        let before: Vec<BridgeSession> = self
            .bridge
            .status
            .as_ref()
            .map(|s| s.sessions.clone())
            .unwrap_or_default();
        if let Some(s) = &status {
            for new in s.sessions.iter().filter(|n| !before.contains(n)) {
                self.toast(
                    format!("{} has a shell on this box ({})", new.name, new.address),
                    1,
                );
            }
        }
        self.bridge.status = status;
        self.bridge_dialog();
    }

    fn bridge_dialog_open(&self) -> bool {
        matches!(self.nav.dialog, Some(d) if matches!(d.kind, DialogKind::Bridge { .. }))
    }

    /// The dialog follows the request: opened for a new one, closed once it
    /// is gone (answered elsewhere, timed out, the computer left).
    pub(super) fn bridge_dialog(&mut self) {
        let asking = self.bridge.asking();
        if self.bridge_dialog_open() && asking != self.bridge.shown {
            self.nav.dialog = None;
            self.cache = None;
            self.sync();
        }
        let Some(id) = asking else {
            return;
        };
        if self.bridge.shown == Some(id) {
            return;
        }
        // "Keep this refresh rate?" reverts on its own if left unanswered:
        // the question waits until it is answered.
        if self
            .nav
            .dialog
            .is_some_and(|d| d.kind == DialogKind::ConfirmMode)
        {
            return;
        }
        if self.asleep {
            self.wake();
        }
        self.bridge.shown = Some(id);
        self.bridge.answered = false;
        self.nav.open_bridge_dialog();
        self.cache = None;
        self.sync();
    }

    /// After a key: a question whose dialog went away unanswered (Home,
    /// the power menu opened over it) is answered no; one that waited for
    /// another dialog comes now.
    pub(super) fn bridge_after_key(&mut self) {
        if self.bridge.shown.is_some()
            && self.bridge.shown == self.bridge.asking()
            && !self.bridge.answered
            && !self.bridge_dialog_open()
        {
            self.bridge_answer(false, false);
        }
        if self.nav.dialog.is_none() {
            self.bridge_dialog();
        }
    }

    pub(super) fn bridge_answer(&mut self, allow: bool, remember: bool) {
        let Some(id) = self.bridge.shown.filter(|_| !self.bridge.answered) else {
            return;
        };
        self.bridge.answered = true;
        self.request(
            "bridged",
            BridgeRequest::Answer {
                id,
                allow,
                remember,
            },
            |r: Result<BridgeResponse, String>| match r {
                Ok(BridgeResponse::Error { message }) => {
                    Some((format!("Debug bridge: {message}"), 2))
                }
                Err(e) => Some((format!("Debug bridge: {e}"), 2)),
                Ok(_) => None,
            },
        );
    }

    pub(super) fn bridge_content(&self, remember: bool) -> (String, String, Vec<DialogOption>) {
        let Some(a) = self
            .bridge
            .status
            .as_ref()
            .and_then(|s| s.asking.as_ref())
        else {
            return (String::new(), String::new(), vec![]);
        };
        (
            "Allow this computer?".into(),
            format!(
                "{} ({}) asks for a root shell on this box through the debug bridge: \
                 it could change anything. Its key: {}. Allow only a computer you know.",
                a.name, a.address, a.fingerprint
            ),
            vec![
                DialogOption {
                    label: "Always allow this computer".into(),
                    checkbox: true,
                    checked: remember,
                    ..Default::default()
                },
                DialogOption {
                    label: "Allow".into(),
                    ..Default::default()
                },
                DialogOption {
                    label: "Don't allow".into(),
                    ..Default::default()
                },
            ],
        )
    }
}
