# 0054: Reset, from Settings, done by init at the next boot

**Decision.** System > Reset offers two rows. Each opens the shell's
dialog over everything, as the power menu does: "Reset settings?" or
"Erase everything?", what goes, then Cancel, focused first so that an OK
pressed by mistake erases nothing, and the reset, in red. Back cancels.

- **Reset settings** removes the settings (`settings.toml` and its
  `.lock` and `.bad` files), Wi-Fi networks (`/data/iwd`), VPNs
  (`/data/wireguard`) and Bluetooth pairings (`/data/bluetooth`).
  Installed apps, their data and what they gave Home stay. With no
  settings file, the box starts in first setup (decision 0045).
- **Erase everything** formats the data partition again: same label,
  same ext4 features (`verity`, `quota`, `project`, decision 0038), as
  the image's post-image scripts make it. The box restarts as it was out
  of the box.

**How.** Settings asks the shell for the dialog
(`SystemRequest::ConfirmReset`); confirmed, the shell sends
`InitRequest::Reset { level }`. init writes
`/data/.reset` (the level, written atomically and synced) and restarts.
At the next boot, init reads it right after mounting the data partition
and before it binds `/data/apps`, makes the state folders or starts any
service. Nothing has the files open, so nothing writes them back:
- for Reset settings, it removes the paths in the list, then the request;
- for Erase everything, it unmounts the partition, runs
  `mkfs.ext4 -F -L <label> -O <features>` on it and mounts it again.

The list lives in one place, `matte_settings::reset`, for the backups
that will use it too.

**Why at boot.** Removing iwd's or the settings' files under running
services would see them written again from memory. Formatting needs the
partition unmounted, and every service has files on it. Doing it before
the services start needs no stopping order and no special case.

**Failures.** A request init can't read is removed and ignored. If the
partition isn't an ext4 device found by its label (no device had the
label), Erase everything is not done and the request is removed: trying
again at every boot would gain nothing. If mkfs fails, the partition is
mounted again as it was, request included. If mkfs stopped halfway and
the partition doesn't mount any more, the tmpfs fallback takes over, as
for any data partition that won't mount.

**Not here yet.** Safe mode, backups and A/B slots (ADRs to come) use
the same request at boot.
