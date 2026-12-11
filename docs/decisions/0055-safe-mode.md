# 0055: Safe mode

**Decision.** The box can start in safe mode: only the system's own
apps, default settings kept in memory until the next restart, nothing
from the Store. It is the same system, not a recovery partition. With A/B
slots (to come), going back to the previous version will be offered
from it too.

**When.** init decides at boot, before any service starts. These come
first to last:
- the data partition didn't mount (`no-data`). The box used to start on
  a tmpfs without saying so; now it says why;
- a request left by the boot before, `/data/.safe-mode`, holding the
  reason. It is read once and removed, so a restart from safe mode is a
  normal one. It is written:
  - by Settings > System > Restart in safe mode (`InitRequest::RebootSafe`,
    `asked`);
  - by init itself when the shell (always the first service) stops three
    times within a minute (`crashes`). init then restarts the box at
    once, instead of restarting the shell with backoff for ever on a
    black screen;
- `matte.safe` on the kernel command line (`asked`).

**What changes.** init sets `MATTE_SAFE_MODE=<reason>` for every service,
which their children inherit, and writes it to `/run/matte/safe-mode`.
- Settings are read from and written to `/run/matte/safe-settings.toml`
  (`matte_settings::settings_path`), a fresh file on a tmpfs. Every
  process uses that same file, so they still agree with each other.
  Nothing written in safe mode can overwrite the settings on the data
  partition, which may be what made the shell stop.
- The shell lists only the system's apps. It doesn't run first setup,
  since default settings are not a new box. It says why the box is in
  safe mode, in a notification kept in the history.
- appd refuses to launch any app (`Unsupported`), whoever asks.
- Settings > System opens on why the box is in safe mode and Restart
  normally. Reset (decision 0054) is the next step if safe mode comes
  back.

**Not done.** If the shell also stops in safe mode, init keeps
restarting it with backoff: there is nothing simpler to show. The
console says why. Holding a key at boot to ask for safe mode needs the
shell, the part that may be broken, so it isn't offered: Settings and
the command line are the ways.
