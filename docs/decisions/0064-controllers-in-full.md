# 0064: Game controllers in full

**Decision.** `matte-input` reads every button and axis of a game
controller, the same way on every controller, besides the navigation it
already gave (decision 0018). That is the W3C "standard gamepad": South,
East, West and North by position (A / Cross is South), both shoulders, both
triggers (a button and an axis 0 to 32767), Back, Start, Guide, both stick
clicks, the D-pad, and both sticks (-32768 to 32767, right and down
positive). Each controller also gets a player number (1 for the first
connected, a freed number is given again) and, when its driver can, rumble.
This is for apps that play games (game streaming, decision to come with the
`input.gamepad` permission): nothing reaches apps yet.

**Why.** Navigation turns a controller into five keys: a game needs the
right stick, the triggers' travel and rumble. Controllers don't agree on
which evdev code is which button: hid-playstation and hid-nintendo follow
the kernel's gamepad specification by position, xpad and xone name X and Y
by their letter (the Xbox X button, on the left, is BTN_X, which is
BTN_NORTH's code), and a cheap USB pad on hid-generic only numbers its
buttons. Games and streaming clients (Moonlight, SDL) expect one layout.

**How.**

- Which control is which comes, in this order, from:
  1. SDL's controller database, its Linux entries
     (`policy/gamepads/gamecontrollerdb.txt`, zlib licence, updated with
     `tools/update-gamepad-db.sh`). An entry is found by bus, vendor,
     product and version (`EVIOCGID`), then by an entry for any version.
     Its button, axis and hat numbers count the node's codes as SDL's
     Linux backend does (`src/lib/input/src/sdl.rs`).
  2. Otherwise the kernel's gamepad codes, with X and Y swapped for xpad
     and xone (the driver is the node's `device/device/driver` in sysfs).
  3. A generic joystick with neither has its numbered buttons taken in the
     usual order (South, East, West, North, shoulders, triggers, Back,
     Start).
- The state is worked out again at each `SYN_REPORT`, and read back from
  the kernel after dropped events. A trigger with only a button gets its
  axis full or empty, a trigger with only an axis gets its button past
  half.
- Rumble uploads one `FF_RUMBLE` effect per controller (`EVIOCSFF`) and
  plays it, through the node the shell already opens read-write: strong
  (low frequency) and weak motors, 0 to 65535, for a length or until the
  next call. The kernel stops it when the node closes.
- `EvdevReader::report_pads(true)` makes the reader wake for a controller's
  change and `take_pads` give the states; off (the default), they're kept
  without waking anyone.

**Not done.** The DualSense's touchpad and motion sensors (their own
nodes, still ignored), player LEDs (hid-playstation, xpad and xone light
their own), paddles and the extra buttons SDL calls misc.

**Testing without a controller.** `tools/qemu-input.c` makes a DualSense
(`dualsense`) and a cheap USB pad (`usbpad`) through uhid, so their kernel
drivers, hid-playstation and hid-generic, read them as real ones: it
answers the DualSense's calibration, pairing and firmware reports, pushes
some controls and prints the rumble it is told. The smoke test checks that
both are laid out by SDL's database.
