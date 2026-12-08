# Building an app

[examples/hello](../../examples/hello) is a complete app in a folder of
its own, outside the Matte workspace. This page goes through what it
needs.

## The crate

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2021"

[dependencies]
matte-app = { git = "https://github.com/RichardDorian/tvos" }
# Your UI's generated code uses slint directly: the same version as the SDK.
slint = { version = "=1.19.1", default-features = false, features = ["std", "compat-1-2"] }

[build-dependencies]
matte-app-build = { git = "https://github.com/RichardDorian/tvos" }
```

`matte-app` brings Slint's software renderer and the platform that draws
for the shell; the app adds nothing else to show its UI.

## build.rs

```rust
fn main() {
    matte_app_build::compile("ui/main.slint");
}
```

It compiles the `.slint` files with the design system importable as
`@matte` (the Inter and Space Grotesk fonts come with it, built into the
program; what they lack, Korean, Japanese and Chinese among others, comes
from the box's Noto Sans CJK, which `matte_app::start` loads):

```slint
import { Theme, Icons } from "@matte/theme.slint";
import { SettingRow, NavEntry, ChoiceRow } from "@matte/types.slint";
import { ListRow, NavItem, OptionRow, AppTile, FocusRing, Switch } from "@matte/components.slint";
import { ChoiceScreen } from "@matte/choice.slint";
```

## main.rs

```rust
slint::include_modules!();

fn main() {
    // First, before any Slint component: connects to the shell.
    let app = matte_app::start().expect("started by the Matte shell");
    let ui = HelloWindow::new().unwrap();
    let handle = app.clone();
    app.on_event(move |event| match event {
        matte_app::Event::Action { action: matte_app::Action::Back, .. } => handle.close(),
        _ => {}
    });
    ui.show().unwrap();
    app.run().unwrap();
}
```

The window inherits `Window`, 1920x1080, with `Theme.ground` as its
background.

## Installing it

An installed app is a folder in `/data/apps` (`policy/apps.toml`, `dirs`)
with its [manifest](manifest.md) and its files:

```
/data/apps/hello/
    app.toml          exec = "bin/hello"
    bin/hello         built for the box (the board's Rust target)
```

The App Store doesn't install such a folder any more ([decision
0060](../decisions/0060-installing-apps.md)): to publish an app, make it a
sandboxed one ([Publishing a sandboxed app](oci-publishing.md)).
By hand, copy the
folder onto the data partition: the shell reads the folders when it
starts, and Home shows the app from then on.

On a PC, `just run-desktop` installs apps into `target-data/apps`: copy
yours there, or run with your own folder in `MATTE_APPS_DIRS` (colon
separated; the first folder is the system's, the second where the
App Store installs), e.g. `MATTE_APPS_DIRS=$PWD/src/apps:$HOME/my-apps`.

`matte-app` loads fontconfig at run time: the box has none, and the
program must need no shared library but glibc's and `libgcc_s`
(`objdump -p` lists them under `NEEDED`).

## Building it for the box

The box's programs are glibc programs for the board's target (Buildroot's
toolchain, `output/<board>/host`). Build with that toolchain's linker and
the same target, e.g. for the Intel board:

```sh
cargo build --release --target x86_64-unknown-linux-gnu \
    --config target.x86_64-unknown-linux-gnu.linker=\"$PWD/output/intel/host/bin/x86_64-linux-gcc\"
```
