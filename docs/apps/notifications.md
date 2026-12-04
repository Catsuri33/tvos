# Notifications

Toasts appear at the top right, over the app, and never take focus.

```rust
app.flash("Saved", Tone::Success);              // shown only
app.notify("Couldn't reach the server", Tone::Warning);   // also kept
```

- `flash`: news the screen already shows, or an answer to the key just
  pressed.
- `notify`: also kept in Quick settings' notifications, for what the
  viewer may have missed (failures, something finished while they were
  away).

`Tone::Success`, `Tone::Info` and `Tone::Warning` choose the icon and its
colour.

The system already tells the viewer what devices, networks, drives and
the player do: an app doesn't repeat it.
