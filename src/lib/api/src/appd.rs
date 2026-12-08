//! `org.tvos.appd.v1` (api/org.tvos.appd.v1.varlink).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.tvos.appd.v1";
pub const INSPECT: &str = "org.tvos.appd.v1.Inspect";
pub const INSTALL: &str = "org.tvos.appd.v1.Install";
pub const UNINSTALL: &str = "org.tvos.appd.v1.Uninstall";
pub const CLEAR_DATA: &str = "org.tvos.appd.v1.ClearData";
pub const ROLLBACK: &str = "org.tvos.appd.v1.Rollback";
pub const LIST: &str = "org.tvos.appd.v1.List";
pub const LAUNCH: &str = "org.tvos.appd.v1.Launch";
pub const READY: &str = "org.tvos.appd.v1.Ready";
pub const STOP: &str = "org.tvos.appd.v1.Stop";
pub const SUSPEND: &str = "org.tvos.appd.v1.Suspend";
pub const RESUME: &str = "org.tvos.appd.v1.Resume";
pub const EXITS: &str = "org.tvos.appd.v1.Exits";
pub const CHANGES: &str = "org.tvos.appd.v1.Changes";
pub const SET_REPOSITORY_KEYS: &str = "org.tvos.appd.v1.SetRepositoryKeys";

pub const ERROR_NO_SUCH_APP: &str = "org.tvos.appd.v1.NoSuchApp";
pub const ERROR_NOT_VERIFIED: &str = "org.tvos.appd.v1.NotVerified";
pub const ERROR_INSTALL_FAILED: &str = "org.tvos.appd.v1.InstallFailed";
pub const ERROR_RUNNING: &str = "org.tvos.appd.v1.Running";
pub const ERROR_NOT_RUNNING: &str = "org.tvos.appd.v1.NotRunning";
pub const ERROR_NOTHING_TO_ROLL_BACK: &str = "org.tvos.appd.v1.NothingToRollBack";
pub const ERROR_UNSUPPORTED: &str = "org.tvos.appd.v1.Unsupported";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Sandboxed,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub id: String,
    pub version: String,
    pub name: String,
    pub class: Class,
    pub permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub versions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub running: bool,
    pub frozen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspected {
    pub manifest: String,
    pub digest: String,
    pub payload_size: i64,
    pub key_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectReply {
    pub app: Inspected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<App>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionReply {
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListReply {
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchReply {
    pub pid: i64,
    pub apis: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExitReply {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i64>,
    pub oom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetRepositoryKeys {
    pub repository: String,
    pub text: String,
}
