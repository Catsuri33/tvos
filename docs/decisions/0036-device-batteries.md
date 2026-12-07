# 0036: Batteries of connected devices

**Decision.** The box shows how full the batteries of connected
controllers, keyboards, mice and headphones are, and says when one should
be charged.

**Where the level comes from.**

| Device | Through |
|---|---|
| Bluetooth LE (Xbox controllers, many keyboards and mice) | BlueZ's `Battery1`, in `BtStatus` |
| PlayStation and Switch controllers, Logitech (receiver or Bluetooth), any keyboard or mouse that reports its battery in HID, Corsair Void and SteelSeries Arctis 1 headsets | the kernel's `power_supply` class, read by devd (`battery.rs`) |
| Bluetooth headphones | HFP: the headphones send it to bluez-alsa, which gives it to BlueZ (`Battery1`) |

devd takes supplies whose scope is `Device`: a laptop's own battery isn't
listed. `tvos_settings::batteries::merged` joins both lists, for the shell
and Settings. A device in both (same Bluetooth address) is listed once, with
BlueZ's level if it has one: it comes in percent from the battery service,
where the driver's can be rough.

Devices that give no percentage (Switch controllers, some Logitech ones)
show a word: "Low", "Medium". A level the driver makes up before the
device's first report, or on an error, counts as unknown: its status says so
(hid-playstation starts at 100%, then gives 0% when charging fails).

**HFP is on** (`hfp-ag` in `policy/bluetooth.toml`, and `BT_RFCOMM` in the
kernel), which decision 0021 had left off: it is the only way most
headphones give their level. No microphone stream is opened and audiod lists
only A2DP, so sound stays as it was. Switching *Calls & microphone* off on a
device's page also takes its level away.

**A look every minute.** hid-playstation, hid-sony and hid-nintendo send no
uevent when the level changes, and generic HID devices only when they send a
report. devd reads again every minute, only while such a device is connected
(an exception in decision 0020), and every 2 s, five times at most, while
one that just came hasn't given its level. It does so on a thread of its own: a read
can ask the device and wait for it, which mustn't hold up the drives.

**What the viewer sees.**

- *Connecting*: a toast with the level, once it is known. Not for what was
  there at boot.
- *Quick settings*: the four emptiest, between the tiles and the
  notifications. They only show: focus doesn't stop on them.
- *Home*: the emptiest one by the clock, only while it is low and not
  charging.
- *A warning* at 20% and at 10%, over a film too, kept in the notifications.
  Each is said once, until the device charges or is 5 points above the limit;
  switching it off and on isn't enough. This is kept for the boot.
- *Settings > Remotes & devices*: with each Bluetooth device, and under
  Batteries for the others.

**Not done.** Xbox controllers over USB or their own receiver (xpad gives no
level), other brands' headset receivers (no kernel driver), each earbud's
own level.
