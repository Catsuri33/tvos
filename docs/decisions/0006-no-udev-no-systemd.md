# 0006: Our own init; no udev, no systemd

`matte-init` mounts, starts the services listed in `services.toml` in order
and supervises them. Device nodes come from devtmpfs; nothing reacts to
them unless one of our services handles that device class. Filesystem
labels (`LABEL=data`) are resolved by init reading the ext4 superblock,
since there is no `/dev/disk/by-label`.

## Starting, logging and stopping (added later)

**Readiness.** Services start in file order. One with `ready_socket` or
`ready_path` is waited for (at most 5 s) before the next service starts,
so the shell has the machine to itself until its socket is up (the splash
is then on screen). init watches the socket's directory with inotify
instead of polling, and stops waiting as soon as the service exits (it is
then restarted with the usual backoff). `after_ready = false` starts a
service right after the previous one without waiting; the next service
that waits also waits for it. D-Bus uses it: it needs nothing from the
shell, and iwd waits for both.

**Logs.** A service's stdout and stderr are one pipe, read by one thread
that owns `/run/log/<name>.log` (development builds: the boot's folder in
`/data/log`), rotated to `<name>.log.1` at 1 MB. (With a pipe and a thread
each, rotation by one left the other writing into the renamed file.)
init.log holds init's own messages only.

The console is a 115200-baud serial port (about 11 KB/s). Echoing every
line to it blocked the copying thread, the pipe filled, and services
blocked in their logger, the shell's render thread included. The console
is now opened non-blocking: a line that doesn't fit is dropped and counted
(`[console: N lines dropped, see /run/log]`). Release builds echo only
warnings, errors and lines not in our logger's format (third-party
daemons, panics); a development build (`matte.dev`) or `matte.console=all`
on the kernel command line echoes everything. The log files always get
every line.

**DRM debug in development builds.** init sets `drm.debug=0x10` (atomic
commits; `matte.drmdebug=<mask>` changes it, 0 turns it off) so that a commit
the kernel finds busy says which object it was busy with. That output is
dozens of lines per commit, so it stays out of `kernel.log`: the last 1500
lines are held in memory, and when the driver says something is busy, timed
out, underran or failed, they are saved with the next 500 in
`drm-trace-<n>.log` (at most 30 a boot), with a pointer line in `kernel.log`.

**Never abort.** Release builds abort on a panic, and PID 1 aborting is a
kernel panic. init and the code it uses never `eprintln!` (it panics when
stderr can't be written) and make threads with `thread::Builder`, handling
the error (`thread::spawn` panics). The shared logger ignores write
errors in every process.

**Shutdown** remounts every `[[mount]]` read-only, the last one first, not
only /data.

**Since.** [Decision 0045](0045-raspberry-pi-decoding.md): the Pi boards
ship `libudev-zero`, a library with libudev's API that reads sysfs, for
FFmpeg to find the HEVC decoder. Still no udev daemon, no device database.
