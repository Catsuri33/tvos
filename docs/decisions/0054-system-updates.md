# 0054: System updates, A/B, from signed OCI releases

**Decision.** Every box has two systems, A and B. An update is written to
the one that isn't running, in the background, and tried at a reboot; the
new system becomes the default only once Home has been shown, otherwise
the next boot is the old one again. Releases are OCI artifacts in a
registry, signed with cosign by a system key. A small Rust service,
`matte-updated`, does it all: no RAUC, no SWUpdate, no U-Boot.

## The disk

The same four partitions on every board:

| # | Name (GPT) | Contents | Size |
|---|---|---|---|
| 1 | `boot` | the ESP (amd, intel, nvidia) or the Pi's FAT boot partition: both systems' kernels | 256 MiB |
| 2 | `system_a` | squashfs root, slot A | 2 GiB |
| 3 | `system_b` | squashfs root, slot B, empty in the shipped image | 2 GiB |
| 4 | `data` | ext4: settings, apps | 256 MiB in the image, grown on first boot |

- **2 GiB roots** (decided 2026-12-13): the squashfs is 92 MiB on intel
  and 78 MiB on qemu today; NVIDIA's libraries will make it bigger. The
  size can't change once boxes are out, so it is generous. Two slots take
  4 GiB, which still leaves most of an 8 GB card to `data`.
- **The Pi 3 stays MBR** (its boot ROM reads nothing else): four primary
  partitions, root by `PARTUUID=7476f533-02` (A) or `-03` (B).
- **Data is last** so it can grow. On first boot init extends partition 4
  to the end of the disk (GPT: the backup table moved there first; MBR:
  entry 4), tells the kernel (`BLKPG_RESIZE_PARTITION`), mounts it and
  grows ext4 online (`EXT4_IOC_RESIZE_FS`), then writes `/data/.grown`.
  Every step looks before it writes, so a power cut anywhere is finished
  by the next boot. `[[mount]] grow = true` in services.toml; the code is
  `matte-disk` (no parted, no growpart), tested on image files.
- **No migration.** Boxes on the old three-partition layout are flashed
  again once (nobody runs Matte for real yet). matte-updated refuses a
  disk whose partitions 2 and 3 aren't `system_a` and `system_b`.

## Which system starts

The kernel command line carries `matte.slot=a|b` and the slot's `root=`.

- **PC boards** (EFI stub, no bootloader): the built-in command line names
  slot A; each boot entry's load options add `root=PARTLABEL=system_<x>
  matte.slot=<x>` after it (x86 puts the built-in line first; the last
  `root=` and `matte.slot=` win). The kernels are
  `\EFI\matte\matte-a.efi` and `matte-b.efi`. matte-updated makes the
  entries "Matte A" and "Matte B" on first boot, through efivarfs
  (mounted by init where it exists, `optional = true`): no efibootmgr.
  - Only "Matte A" and "Matte B" are ever written. Other `Boot####` entries
    (the firmware's, another OS's) are not rewritten, and one the firmware
    won't return (EIO) keeps its number taken instead of being reused. An
    unreadable `BootOrder` is never rewritten from scratch. If the firmware
    refuses one of our entries, a new number is tried, and found again on the
    next boots instead of making another; if that fails too, the
    error names the entry.
  - Trial: `BootNext`, one boot only; a hang or a crash falls back to
    `BootOrder`.
  - Good: the slot first in `BootOrder`, its kernel copied to
    `\EFI\BOOT\BOOTX64.EFI` for firmware that forgets its entries.
  - The fallback copy boots with no load options, so with the built-in
    line: slot A's root. If the good system is B, that boot runs B's kernel
    on A's root until matte-updated has made the entries again (it notices
    one `matte.slot=` alone). Rare, and logged.
- **Raspberry Pis**: each slot's boot files (kernel, device trees,
  overlays, `cmdline.txt`) are in a folder of the boot partition, `a/` or
  `b/`; `config.txt` is `include common.txt` and `os_prefix=a/`. The
  slot's `overlays/` holds a `README`: without it the firmware ignores
  `os_prefix` for overlays, looks in `/overlays/`, and silently skips the
  display overlay (no KMS: a black screen). The
  kernel takes the firmware's command line (`CMDLINE_FROM_BOOTLOADER`
  instead of `CMDLINE_FORCE`): the slot's cmdline.txt, made from the
  built-in line, ends with `cgroup_enable=memory`, which undoes what the
  firmware adds (`cgroup_disable=memory`, decision 0042). arm64 has no
  `CMDLINE_EXTEND`, so this was the way to keep one kernel per slot rather
  than building it twice. Not yet checked on hardware.
  - Pi 4 and 5, trial: `tryboot.txt` names the other folder; init reboots
    with `reboot(2)`'s `0 tryboot` (`RebootTryboot`), and the firmware
    reads tryboot.txt for that boot only.
  - Good: config.txt rewritten (temporary file, fsync, rename, fsync the
    folder; the previous one kept as `config-prev.txt`). FAT renames
    aren't atomic: a cut at the wrong moment can leave config.txt torn and
    the firmware on its defaults. The window is a few milliseconds per
    update.
  - **Pi 3: no tryboot** (it is the Pi 4 and 5's EEPROM bootloader's), so
    no automatic rollback (decided 2026-12-13): an update switches
    config.txt directly, and a system that doesn't start means flashing
    the card again. U-Boot with a boot counter was the alternative.
- **QEMU** boots `-kernel` with root on a whole disk: no second system,
  and matte-updated says so. The tests use a fake boot control; the real
  EFI flow is tested on the intel or amd image under OVMF.
- `panic=10` on every release command line: a system whose init dies
  restarts, and a trial goes back.

## Releases

One OCI image index per version, tagged with the version, in
`ghcr.io/richarddorian/matte-system` (`/etc/matte/update.toml` changes it,
for a manufacturer hosting its own). One manifest per **board**: the
selection is by the `org.matte.board` annotation (intel, amd and nvidia
are all amd64; the Pis all arm64), the architecture kept as a check
(`matte-oci`'s `set_board`). A manifest has `artifactType
application/vnd.matte.system.v1`, the annotations `org.matte.board` and
`org.opencontainers.image.version`, and two layers:

- `application/vnd.matte.system.rootfs.squashfs`: the squashfs, as is
  (already compressed);
- `application/vnd.matte.system.kernel` (PC boards: the EFI stub kernel)
  or `application/vnd.matte.system.kernel.tar` (Pis: the slot folder, its
  cmdline.txt with `@ROOT@` where the slot's root goes).

`tools/push-system.sh` pushes and signs; release.yml runs it on every tag,
nightly.yml every night main changed. The first install is still the disk
image of each board (`disk.img.xz`); updates never use it.

Nightlies are the development variant (`<board>-dev`: a root shell on the
serial port, boot logs kept on the data partition), stable, beta and rc
the plain one (decided 2026-12-13). Both carry the same board name, so a
box takes whichever variant its channel's newest version is: a box on
nightly switches to the plain variant when a beta or rc outranks the
nightlies, and back with the next nightly; a development stick on beta or
stable becomes the plain variant at its first update.

**Signatures.** cosign, key-based, simple signing, no transparency log,
exactly as for apps (decision 0036, `matte-app-trust`): `--recursive`
signs the index and each board's manifest, and the box checks its board's
manifest. The keys are in the image, `/etc/matte/update-keys/<id>.pem`;
a key id listed in `update-keys/revoked` verifies nothing. Rotation: a
release signed by the old key ships the new one; revocation: a release
lists the old id. The private key is the repository secret
`COSIGN_SYSTEM_KEY` (password `COSIGN_SYSTEM_PASSWORD`), so CI signs
releases and nightlies (decided 2026-12-13). Anything unsigned, signed by
another key, for another board, or whose manifest names another version
than its tag is refused before a byte of it is written.

## Versions and channels

Semver tags. A box follows one channel (`matte-release`):

| Channel | Accepts | Example |
|---|---|---|
| stable | `X.Y.Z` | `0.2.0` |
| beta | stable, `-beta.N`, `-rc.N` | `0.2.0-rc.1` |
| nightly | beta, `-nightly.YYYYMMDD` | `0.3.0-nightly.20261213` |

It takes the highest version its channel accepts, by semver precedence,
only if higher than the one running: **never a downgrade**, so leaving
nightly for stable waits for a stable newer than the installed nightly.
Prerelease identifiers compare as text (`beta < nightly < rc`), so
nightlies are numbered as the next release (`0.3.0-nightly.*` after
`0.2.0`), or as the release of a newer beta or rc tag (`0.3.1-nightly.*`
after `0.3.1-beta.0`): numbered after the stable alone, they would sort
below that beta and boxes on nightly would stop taking them. Release
candidates go to beta; there is no rc channel. The moving tags
(`latest`, `beta`, `nightly`) are for people; boxes compute the version. A version whose trial failed is not offered again.

The version and board are in the image: `/etc/matte/version` and
`/etc/matte/board`, both written by `post-build.sh`. The version has one
source, `[workspace.package]` in `src/Cargo.toml`, read and written by
`tools/version.sh`: CI sets it to the tag (or the nightly's number), semver
checked, before it builds, so the crates (`CARGO_PKG_VERSION`), the matte
package and the image all say the same version. The change is not
committed: the workspace says `0.0.0-dev`, so a local build is never
mistaken for a release.

## matte-updated

A service (after netd; varlink `org.matte.update.v1` on
`/run/matte/update.varlink`, root only, ADR 0039's conventions) and a
command line for tests (`status`, `check`, `install <rootfs> <kernel>`,
`reboot`).

1. **Check** 90 s after start, then every 6 h give or take a tenth; 30
   min after a failure. Tags, the version, the board's manifest, its
   signature.
2. **Write** the root layer straight onto the other slot's partition,
   hashed as it streams. Its first 4 KiB (the squashfs superblock) are
   zeroed first and written last, once the digest matched, so a slot that
   is half written, after a bad download or a power cut, holds no
   filesystem and can't be booted; the next check writes it from scratch
   (one blob, no resume). Then the partition is read back from the disk
   and hashed again. Never the running slot, never `data`.
3. **Kernel layer** into the slot's place on the boot partition, mounted
   only while it is written.
4. **Ready.** The box restarts into it when nobody is watching: the shell
   asleep or the TV in standby (cecd), and nothing playing (the shell
   keeps `/run/matte/asleep` and `/run/matte/playing`), for five minutes;
   or at "Restart to update" in Settings. Never during playback. A restart
   from the power menu restarts the running system: only matte-updated's
   restart tries an update, so it knows a trial was asked for.
5. **Trial.** Before restarting it records the trial (version, slot, this
   boot's id) in `/data/update/state.json`. The new system's matte-updated
   waits for `/run/matte/home-shown` (the shell writes it when the splash
   gives way to Home or first setup), then a minute; if the shell didn't
   restart more than once meanwhile, it marks the slot good. No Home in
   five minutes, or a crash loop: it restarts, and the old system starts.
6. **Rollback** seen from the old system: a trial recorded from another
   boot, and the box is not on that slot. The version is recorded as
   failed, a toast says "Update X didn't start: Matte went back to Y",
   and Settings shows it.

Downloads and writes run at nice 19, in the idle I/O class, in a cgroup
with the smallest CPU and I/O weights, slower still while something plays
(1 MiB/s on the Pi 3, 4 MiB/s elsewhere) unless the viewer asked for it
now ("Check now" then the download runs at full speed through `Apply`).

**Automatic updates** (`automatic_updates` in settings.toml, on by
default) is the viewer's switch, asked in first setup (decision 0045) and
in Settings > Updates. Off, matte-updated neither checks on its timer nor
restarts into a ready update when idle: only Check now (which checks and
downloads) and Restart to update do. It reads the setting before each
timed check, and on a new box only once setup is done, so nothing is
downloaded before the viewer has answered. An older system without the
key ignores it and updates on its own, as it did.

## Data compatibility

Both systems share `/data`, and a rollback runs the **older** system on
data the newer one may have touched. So:

- Settings and state formats only **add** fields, and readers ignore the
  ones they don't know: no `serde(deny_unknown_fields)` on anything kept
  on `/data` (settings.toml, state.json, the update status).
- A change that can't be additive copies the old file to
  `<name>.v<N>.bak` before migrating, and an older version that finds a
  format it doesn't know reads the backup.
- **Reviewers check this on every change to a settings or state format.**

## Settings

System > Version opens Updates: the version, Check now (with the state,
the progress, why it failed), Restart to update when one is ready, the
Automatic updates switch, the channel, and a warning row after a
rollback. The channel row opens the
Choice screen, as Tone mapping does: Stable "Tested releases.", Beta
"Release candidates, a few weeks early.", Nightly "Built every night. May
break."

## Not yet

- Run on hardware: the Pis' cmdline.txt and tryboot, real firmware's
  boot entries. Checked so far: unit tests (tables, signatures, the EFI
  variables' encoding, GPT/MBR edits, writes cut short, the trial flow on
  a fake boot control).
- Resuming a download (range requests): a cut download starts again.
- Deltas: every update is the whole root.
- Updating the Pis' firmware files (start4.elf and the rest) and the
  boot partition's layout.
