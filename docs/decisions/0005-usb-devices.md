# 0005: Every USB device is accepted

**Decision.** There is no USB allowlist. Any keyboard, remote, game
controller, drive, network adapter or CEC adapter works when plugged in:
the kernel binds whichever built-in driver fits, as on a desktop. devd logs
each device and tells the shell, which shows "<name> connected" (drives are
announced by their volumes instead, hubs not at all).

What is decided is which drivers exist: the kernel is built without
modules, so a device works only if its driver is in the board's
`linux.fragment`. Besides generic HID, that is xpad (Xbox and XInput
pads on a cable, the Xbox 360 receiver), microsoft (Xbox One S and Series
over Bluetooth), sony / playstation (PS3, PS4, PS5), nintendo (Switch Pro,
Joy-Con), steam (Steam Controller, Steam Deck), and the Apple, Logitech
and Microsoft HID drivers for keyboards with quirks. The controllers'
drivers are built with their rumble (force feedback) for the games an app
streams; nothing uses it before apps get the controllers whole. The Xbox
Wireless Adapter's driver, out of tree, is built in too, and its firmware
downloaded when the viewer asks (decision 0063). What
the buttons do is in `policy/keymaps/`. The shell detects keyboards,
remotes and gamepads from each node's capabilities (decision 0018). A
controller's D-pad, hat and left stick all move the focus.
Mice and touchpads work too, for the app that reads them (decision 0069):
generic HID for mice, hid-multitouch for precision touchpads and
hid-magicmouse for Apple's Magic Mouse and Magic Trackpad.

**Why.** The user wants to plug in any keyboard or controller. An allowlist
(the first version of this decision: `authorized_default=0` on every root
hub, then `authorized=1` only for devices in `policy/usb-devices.toml`)
meant every new accessory needed an entry first.

**Consequences.** A USB device posing as a keyboard (BadUSB) is accepted
like any keyboard; the box has no secrets behind its UI and no shell to
type into, so this is accepted. Storage still follows
`policy/storage.toml` (read-only mounts, system disks never offered).
Bluetooth controllers end up the same way: paired from Settings, they are
HID devices to the same kernel drivers (decision 0011).
