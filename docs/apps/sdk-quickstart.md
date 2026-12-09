# Quickstart: a sandboxed app with matte-sdk

[`examples/oci-hello`](../../examples/oci-hello) is the complete app:
an animation drawn in software, the viewer's drives listed through the
storage API, Back to leave.

```toml
[dependencies]
matte-sdk = { git = "https://github.com/RichardDorian/tvos" }
```

```rust
use matte_sdk::{App, Event};

fn main() {
    let app = App::connect().expect("the system");
    let mut surface = app.create_surface(1280, 720).unwrap();
    let mut free = vec![true; surface.buffer_count()];
    let mut draw = |s: &mut matte_sdk::Surface, free: &mut Vec<bool>| {
        if let Some(i) = free.iter().position(|f| *f) {
            s.buffer_mut(i).fill(0x40); // R, G, B, A bytes, premultiplied
            free[i] = false;
            s.commit(i, &[]).unwrap();
        }
    };
    draw(&mut surface, &mut free);
    app.ready().unwrap();
    for e in app.events() {
        match e {
            Event::Released(i) => free[i] = true,
            Event::Frame => draw(&mut surface, &mut free),
            Event::Action(a) if a == "back" => app.request_quit().unwrap(),
            Event::Stop | Event::Closed => break,
            _ => {}
        }
    }
}
```

The rules:

- Draw into a buffer only between its `Released` and your next `commit`
  of it. The SDK gives you three.
- Call `ready()` after your first commit. An update that never does is
  rolled back.
- On `Stop`, save and exit. You have a second.
- Your files: `/data` (kept), `/cache` (the system may empty it), `/tmp`
  (64 MiB, gone at exit). Everything else is read-only.
- No network unless the manifest asks for `network`. No device nodes but
  `null`, `zero`, `random`, `urandom`.

Then package it: [Publishing](oci-publishing.md).
