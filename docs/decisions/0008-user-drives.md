# 0008: User drives and the Files app

## Decision

devd owns storage. It mounts drives the user plugs in and publishes them as
a volume list; the shell's Files app browses only those volumes.

- **What counts as a user drive.** Any physical block device except:
  every disk holding something the system mounted at boot (read-only root,
  `/data`, and with them the EFI partition on the same disk), filesystems
  whose label is in `system_labels` (so the settings partition stays hidden
  even if mounting it failed), and virtual devices (loop, ram, zram, dm).
- **How it is mounted.** Under `/run/media/<device>`, read-only, always
  `nosuid,nodev,noexec,noatime`. Formats and their mount options are listed
  in `policy/storage.toml` (FAT32, exFAT, NTFS via ntfs3, ext4). Anything
  else is listed as unsupported, never guessed at.
- **USB.** Mass storage is accepted by *interface* class (08), and only when
  every interface of the device is on the list: a "stick" that also exposes
  a keyboard stays unauthorized. The kernel reads the descriptors before
  authorization, so the check happens before any driver binds.
- **Browsing.** Names come from `read_dir` below the mount point and
  symlinks are never followed, so Files can't reach anything off the drive.
  Hidden files and OS bookkeeping folders (`System Volume Information`,
  `$RECYCLE.BIN`, `lost+found`, ...) are not listed.

## Why

Read-only because nothing on the box writes to drives yet, and a stick
pulled out without ejecting then can't be corrupted; it also makes "eject"
unnecessary. Excluding by "what the system mounted" works for both layouts
we ship: the AMD box (EFI, root, data on one NVMe) and QEMU (root and data on
separate virtio disks), without hard-coding device names.

## Not done

Opening files: video and music need the decoder (decision 0003), photos a
viewer. SD card readers (MMC, Realtek PCIe readers) aren't in the AMD kernel
yet.
