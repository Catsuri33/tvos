# 0065: Game controllers for apps

**Decision.** An app whose manifest has the `input.gamepad` permission gets
the game controllers in full while it is on screen: every button and axis
(decision 0064) over `org.matte.ui.v1`, and rumble. Meanwhile the
controllers no longer move the focus: the shell drops their navigation,
and only Guide (Xbox, PS, Steam, Home) held a second goes Home. A remote
and a keyboard navigate as before. Off screen (Home, another app, asleep),
the controllers are the shell's again.

**Why.** Game streaming (Moonlight, Kyber later) sends every control to the
PC and plays its rumble. The controllers stay out of the sandbox: no
`/dev/input`, no other app's or the system's keys, nothing read while the
app isn't seen, and one layout whatever the controller (decision 0064).
Guide held is the way out a game can't take, like Home on a remote; a short
press is the app's (games open their own menu with it).

**How.**

- `Event.kind` gains `pad_added` (`pad`, `name`, `player`, `rumble`),
  `pad_removed` (`pad`) and `pad` (`pad`, `buttons`: one bit per button in
  the W3C standard gamepad's order, `axes`: left X, left Y, right X, right Y,
  left trigger, right trigger). The app gets `pad_added` for each
  controller when it comes on screen, `pad_removed` for each when it leaves,
  then each controller's state a first time and at every change.
- `Rumble(pad, strong, weak, duration_ms)`: strong is the low-frequency
  motor, weak the high-frequency one, 0 to 65535, for `duration_ms` or
  until the next call if 0. It is dropped unless the calling run has the
  controllers; what the app left rumbling stops when they are taken back.
- In the shell, the input thread's `PadControl` turns following the
  controllers on and off and passes rumble, waking the reader through an
  eventfd. States go straight to the app without rebuilding the UI.
- `matte-sdk`: `Event::PadAdded`, `Event::PadRemoved`, `Event::Pad`,
  `App::rumble`, and `buttons` and `axes` constants.
- The Store lists the permission as "Reads your game controllers".
- `examples/gamepad-sandboxed` shows them; `tools/qemu-apps.py` checks it
  in QEMU with a DualSense made through uhid (its trigger and OK rumble
  it).

**Not done.** System apps (the native SDK) don't get controllers. A
keyboard and a mouse as they are came later, as permissions of their own
(decision 0069).
