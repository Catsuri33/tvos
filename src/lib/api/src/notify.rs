//! `org.matte.notify.v1` (api/org.matte.notify.v1.varlink, decision 0040).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.matte.notify.v1";
pub const NOTIFY: &str = "org.matte.notify.v1.Notify";

pub const ERROR_TOO_LONG: &str = "org.matte.notify.v1.TooLong";
pub const ERROR_TOO_OFTEN: &str = "org.matte.notify.v1.TooOften";

/// Characters in one toast, at most.
pub const MAX_TEXT: usize = 200;
/// Toasts an app may show in a minute.
pub const PER_MINUTE: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Success,
    Info,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notify {
    pub text: String,
    pub tone: Tone,
    pub history: bool,
}
