# Building an app

[examples/hello](../../examples/hello) is a complete app in a folder of
its own, outside the TV OS workspace. This page goes through what it
needs.

## The crate

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2021"

[dependencies]
tvos-app = { git = "https://github.com/RichardDorian/tvos" }
# Your UI's generated code uses slint directly: the same version as the SDK.
slint = { version = "=1.19.1", default-features = false, features = ["std", "compat-1-2"] }

[build-dependencies]
tvos-app-build = { git = "https://github.com/RichardDorian/tvos" }
```

`tvos-app` brings Slint's software renderer and the platform that draws
for the shell; the app adds nothing else to show its UI.

## build.rs

```rust
fn main() {
    tvos_app_build::compile("ui/main.slint");
}
```

It compiles the `.slint` files with the design system importable as
`@tvos` (the Inter and Space Grotesk fonts come with it, built into the
program):

```slint
import { Theme, Icons } from "@tvos/theme.slint";
import { SettingRow, NavEntry, ChoiceRow } from "@tvos/types.slint";
import { ListRow, NavItem, OptionRow, AppTile, FocusRing, Switch } from "@tvos/components.slint";
import { ChoiceScreen } from "@tvos/choice.slint";
```

## main.rs

```rust
slint::include_modules!();

fn main() {
    // First, before any Slint component: connects to the shell.
    let app = tvos_app::start().expect("started by the TV OS shell");
    let ui = HelloWindow::new().unwrap();
    let handle = app.clone();
    app.on_event(move |event| match event {
        tvos_app::Event::Action { action: tvos_app::Action::Back, .. } => handle.close(),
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

The shell reads the folders when it starts: Home shows the app from then
on. There is no store yet; copy the folder onto the data partition.

On a PC, run the system with `just run-desktop`, after adding the folder
that holds yours to `TVOS_APPS_DIRS` (colon separated; the first folder is
the system's, the others installed apps), e.g.
`TVOS_APPS_DIRS=$PWD/src/apps:$HOME/my-apps`.

## Building it for the box

The box's programs are glibc programs for the board's target (Buildroot's
toolchain, `output/<board>/host`). Build with that toolchain's linker and
the same target, e.g. for the Intel board:

```sh
cargo build --release --target x86_64-unknown-linux-gnu \
    --config target.x86_64-unknown-linux-gnu.linker=\"$PWD/output/intel/host/bin/x86_64-linux-gcc\"
```
