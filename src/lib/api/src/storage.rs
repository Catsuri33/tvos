//! `org.tvos.storage.v1` (api/org.tvos.storage.v1.varlink).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.tvos.storage.v1";
pub const LOCATIONS: &str = "org.tvos.storage.v1.Locations";
pub const LIST: &str = "org.tvos.storage.v1.List";
pub const OPEN: &str = "org.tvos.storage.v1.Open";
pub const CREATE: &str = "org.tvos.storage.v1.Create";

pub const ERROR_NOT_FOUND: &str = "org.tvos.storage.v1.NotFound";
pub const ERROR_PERMISSION_DENIED: &str = "org.tvos.storage.v1.PermissionDenied";
pub const ERROR_INVALID_NAME: &str = "org.tvos.storage.v1.InvalidName";
pub const ERROR_EXISTS: &str = "org.tvos.storage.v1.Exists";

pub const LIST_PAGE: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub handle: String,
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocationsReply {
    pub locations: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub handle: String,
    pub offset: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListReply {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub handle: String,
    pub write: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenReply {
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub directory: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReply {
    pub handle: String,
}
