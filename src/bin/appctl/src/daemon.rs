//! The commands that go through appd (`org.tvos.appd.v1`). Filled in with
//! appd (phase 2).

use std::path::Path;

pub fn run(
    cmd: &str,
    _args: &[String],
    _repo: Option<&Path>,
    _insecure: &[String],
) -> Result<bool, String> {
    Err(format!("{cmd}: appd isn't there yet"))
}
