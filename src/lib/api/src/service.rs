//! `org.matte.service.v1` (api/org.matte.service.v1.varlink): appd hands a
//! service the listening socket of one app's API.

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.matte.service.v1";
pub const ATTACH: &str = "org.matte.service.v1.Attach";
pub const DETACH: &str = "org.matte.service.v1.Detach";
pub const ERROR_UNKNOWN_API: &str = "org.matte.service.v1.UnknownApi";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    None,
    Read,
    Readwrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attach {
    pub app: String,
    pub uid: i64,
    pub api: String,
    pub media: Media,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detach {
    pub app: String,
}
