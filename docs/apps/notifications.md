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

Both show the app's icon (`icon` in its [manifest](manifest.md)) beside
the text. If it can't be read, the tone's shows instead: `Tone::Success`,
`Tone::Info` and `Tone::Warning` choose that icon and its colour.

The system already tells the viewer what devices, networks, drives and
the player do: an app doesn't repeat it.
