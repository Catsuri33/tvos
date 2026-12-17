# 0069: Keyboards and mice for apps

**Decision.** An app may get the keyboards' keys as they are
(`input.keyboard`) and the mice's and touchpads' motion (`input.mouse`),
two permissions of their own. It has them only once it asks
(`CaptureInput`) and only while it is on screen; each half needs its
permission. Meanwhile the keyboards make no actions and type nothing, but
for the way out: KEY_HOMEPAGE, or Ctrl+Alt+Esc, goes Home. Remotes and
controllers are never captured: a remote's Back still reaches the app as
an action. Off screen (Home, the player, the system keyboard, asleep), the
system takes them back, releases for the app what it held, and gives them
again when the app comes back.

**Why.** Game streaming (Moonlight) plays PC games with a keyboard and a
mouse, wired or Bluetooth. As for controllers (decision 0065), no
`/dev/input` enters the sandbox and nothing is read while the app isn't
seen. Capturing on request, not for the whole time on screen, keeps the
keyboard navigating an app's own screens (its menus, its settings) like
any other; only the game takes it. Two permissions, because an app may
want only one (a drawing app wants the mouse, not the keys), and a viewer
should see which. Ctrl+Alt+Esc is a chord no game binds alone, and Esc
alone, which games use, is the game's.

**How.**

- The shell reads mice (relative X and Y, and a left button) and
  touchpads (absolute X and Y and a finger, not a touchscreen) as two new
  `DeviceKind`s. Uncaptured, their events are read and dropped: the shell
  has no pointer. A keyboard or remote with a pointer on the same node
  (one receiver for both, an air mouse) keeps its role, and its pointer
  part counts when captured.
- `matte-input` turns a touchpad into a mouse: one finger moves (12 counts
  a millimetre, from the kernel's resolution), two scroll with the page
  (a notch every 4 mm), a tap clicks (two fingers: right), and a
  clickpad's own click is left, or right with two fingers down. Drivers:
  hid-multitouch (precision touchpads) and hid-magicmouse (Apple's), now
  built in; plain mice need only generic HID.
- Captured, every key of a keyboard goes to the app as it is: its evdev
  code (a position, whatever the layout), down or up, modifiers included,
  without repeats. The pointer goes as relative motion, the buttons held
  during it, and the wheels in 120ths of a notch; motion is merged per
  batch, and a new event starts whenever the buttons change, so a click is
  never merged away.
- `org.matte.ui.v1`: `CaptureInput(keyboard, mouse)`; `Event.kind` gains
  `key` (`key`, `pressed`) and `pointer` (`dx`, `dy`, `buttons`, `wheel`,
  `hwheel`). They reach only the app that asked and has the permission, so
  an older SDK never sees them.
- In the shell, the input thread's `PadControl` turns the capture on and
  off; keys and motion go straight to the app without rebuilding the UI.
  Keys are never logged.
- `matte-sdk`: `App::capture_input`, `Event::Key`, `Event::Pointer`, and
  `pointer` constants.
- The Store lists the permissions as "Reads your keyboard as it is" and
  "Reads your mouse and touchpad"; Settings > Remotes & devices lists mice
  and touchpads.
- `examples/gamepad-sandboxed` captures them on Space and lets them go on
  Esc; `tools/qemu-apps.py` checks it in QEMU with a mouse and a touchpad
  made through uinput.

**Not done.** System apps (the native SDK) don't capture. The shell draws
no cursor: an app that wants one draws it (a streamed PC draws its own).
Absolute pointing (a touchscreen, a drawing tablet) isn't read.
