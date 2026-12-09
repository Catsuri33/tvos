//! Build-script helper for Matte apps (docs/apps/building.md).
//!
//! In the app's `build.rs`:
//!
//! ```no_run
//! fn main() {
//!     matte_app_build::compile("ui/main.slint");
//! }
//! ```
//!
//! and in its `.slint` files the system's design system, the same the
//! shell draws with:
//!
//! ```slint,ignore
//! import { Theme, Icons } from "@matte/theme.slint";
//! import { ListRow, NavItem } from "@matte/components.slint";
//! ```

use std::collections::HashMap;
use std::path::PathBuf;

/// Where the design system's `.slint` files are.
pub fn design_system_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../app/ui")
}

/// The configuration apps (and the shell) compile their UI with: the
/// design system as `@matte`, the style its components expect.
pub fn config() -> slint_build::CompilerConfiguration {
    let libs = HashMap::from([("matte".to_string(), design_system_dir())]);
    slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_library_paths(libs)
}

/// Compile `path` (relative to the crate) for `slint::include_modules!()`.
/// Panics with the compiler's message if it doesn't compile.
pub fn compile(path: &str) {
    slint_build::compile_with_config(path, config())
        .unwrap_or_else(|e| panic!("compiling {path}: {e}"));
    println!("cargo:rerun-if-changed={}", design_system_dir().display());
}
