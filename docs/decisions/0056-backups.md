# 0056: Backups on a USB drive, encrypted with a passphrase

**Decision.** Settings > System > Backup saves the box's settings and
networks to a USB drive, and restores them from one. Moving to a new box,
reflashing (the A/B slots to come need a new partition layout), or
undoing an Erase everything (decision 0054) is then a matter of minutes.

**What it holds.** Three categories, each with a switch, all on by
default:
- **Settings**: `settings.toml`, Home's arrangement included;
- **Wi-Fi networks**: `/data/iwd`, with their passwords;
- **VPNs**: `/data/wireguard`, with their private keys.

A category with nothing on the box is left out of it.

Not in it:
- Bluetooth pairings: their keys belong to this box's adapter.
- Installed apps and their data: apps come from the Store again, and
  their data may be large and is the app's to keep.
- Credentials for app repositories (#108) aren't on main yet.

Listing the installed apps, for the Store to install them again, is the
next step.

**Encryption.** On by default: a passphrase, typed twice, at least 8
characters. The file is an [age](https://age-encryption.org) file with
that passphrase (scrypt, work factor 2^16: about a second on a Raspberry
Pi 4, 64 MiB). Encrypt can be turned off:
- with Wi-Fi networks or VPNs in it, the row then warns, in red, that
  their passwords and keys are readable by whoever has the drive;
- with Settings alone, it only says anyone can read it.

The passphrase can't be recovered, and the row says so.

**Format.** `matte-<date>-<time>.matte-backup`: a gzipped tar of
`manifest.toml` (format, Matte's version, date, categories, encrypted
or not), then the files under `data/`, by their path on the data
partition. A backup with a newer format than the box knows is refused,
not half-read. Files larger than 32 MiB aren't opened.

**Saving to a drive.** Drives stay mounted read-only (decision 0008).
Settings writes the backup to `/data/exports/` (0600), then asks devd
(`DevRequest::Save`):
1. devd remounts that drive writable;
2. it copies the file under a temporary name, syncs it and renames it, so
   a drive pulled out meanwhile never holds half a backup;
3. it remounts the drive read-only, whatever happened;
4. it removes the file from exports.

devd copies only from `/data/exports/`, by plain file name: no client
can have it copy anything else off the box. An existing file is never
overwritten.

**Restoring.** The backups at the top of each drive are listed under
RESTORE. An encrypted one asks for its passphrase. Opened, it shows when
and by which Matte it was made, and a switch per category it holds.
Restore and restart writes the chosen categories to `/data/.restore/`,
with the list of categories written last. init moves them in place at the
next boot, right after a reset if one was asked for, before any service
runs, as a reset is done (decision 0054). A `.restore` without its list
is an unfinished one and is dropped.

**Not here yet.** Restoring from first setup, and saving or restoring
over the network: the USB drive is the only way for now.
