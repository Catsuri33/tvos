//! `org.matte.lifecycle.v1` (api/org.matte.lifecycle.v1.varlink).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.matte.lifecycle.v1";
pub const READY: &str = "org.matte.lifecycle.v1.Ready";
pub const EVENTS: &str = "org.matte.lifecycle.v1.Events";
pub const REQUEST_QUIT: &str = "org.matte.lifecycle.v1.RequestQuit";
pub const OPEN_URL: &str = "org.matte.lifecycle.v1.OpenUrl";

pub const ERROR_NO_HANDLER: &str = "org.matte.lifecycle.v1.NoHandler";
pub const ERROR_ALREADY_LISTENING: &str = "org.matte.lifecycle.v1.AlreadyListening";
pub const ERROR_INVALID_URI: &str = "org.matte.lifecycle.v1.InvalidUri";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Suspend,
    Resume,
    Stop,
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventReply {
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenUrl {
    pub uri: String,
}
