# 0020: Events, not polling

**Decision.** A Matte process sleeps until something tells it to look:
a kernel event, a D-Bus signal, a message from another process, a file
changing, or a deadline of its own. Nothing looks again "every N
seconds" in case something changed. A periodic look is allowed only as a
logged fallback where the event source is missing (inotify or kernel
uevents not available), and for real timing (playback pacing, position
reports while playing).

**Where the events come from.**

| Process | Follows | Through |
|---|---|---|
| btd | BlueZ's adapter and devices | `matte_dbus::Follower`: `InterfacesAdded` / `InterfacesRemoved` / `PropertiesChanged`, one full read at start and when bluetoothd restarts (`NameOwnerChanged`) |
| netd | iwd's station and networks | the same follower; `GetOrderedNetworks` asked again on each change (iwd has no signal-strength property) |
| devd | the batteries of connected devices | uevents (`power_supply`); several drivers send none when the level changes: a look every minute, only while such a device is connected (decision 0036) |
| netd | the VPN's handshakes | no event exists: a look when the next one is due, at most every 2 s for the first 20 s, then about every 3 minutes, only while a VPN is on (decision 0032) |
| netd | the time | no event exists: asked every 12 hours, sooner after a failure, only with a network (decision 0035) |
| Settings | the VPN's statistics | no event exists: read every 2 s, only while their page is open (decision 0032) |
| the shell | CPU, memory, load and temperature for the system stats overlay | no event exists: read every second, only while Settings > Diagnostics turns it on and the screen is awake |
| audiod | sound cards; jacks and HDMI ELD; Bluetooth sinks | kernel uevents (`sound`); ALSA control events (`SNDRV_CTL_IOCTL_SUBSCRIBE_EVENTS`); the follower on bluez-alsa |
| cecd | adapters; its own addresses; the TV's EDID for a Pulse-Eight | uevents (`cec`, `tty`, `drm`); the CEC device's events (`CEC_DQEVENT`) |
| every reader of the settings | the settings file | inotify on its directory (`matte_settings::Reader::watched`) |
| the shell | audiod, init, cecd, netd, btd, devd | a subscription to each: the service pushes its status on every change (`Publisher`) |
| the player | the active output | a subscription to audiod |
| the shell's display loop | a frame published while paused | `PlayerEvent::Frame` |
| the shell's deadlines | toasts, the deferred save, the screen saver, the clock... | one timer set for the earliest (`Shell::next_tick`) |
| the input reader | `/dev/input` | inotify only (no periodic rescan) |
| clients of a service or of D-Bus | its socket appearing | inotify on the run directory (`Connection::connect_wait`, `SystemBus::wait`) |

**Rules that keep it working.**

- Subscribe before reading the current state, so nothing that changes in
  between is missed.
- A service's loop is woken (`matte_ipc::Wake`) by everything its status
  depends on: signals, requests that change its state, the settings file.
  Wakes that come while it works are merged.
- A loop that waits on deadlines only counts the ones still ahead: a
  deadline in the past whose condition isn't met yet (a mode revert
  waiting for the player to close) is looked at on the next event, never
  in a busy loop.
- Signals are drained as they come and never behind a lock held across a
  D-Bus call (zbus stops reading the connection while a subscription's
  queue is full).

**Why.** Polling costs CPU and wake-ups on an idle box, and still shows
changes late (up to a period). With events, an idle Matte sleeps, and a
change shows as soon as it happens.
