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
- **USB.** Every USB device is accepted (decision 0005): the kernel's
  mass-storage driver binds to any interface of class 08, whatever else
  the device has. devd only uses the interface classes to decide what to
  announce: a device whose interfaces are all mass storage is announced by
  its volumes once mounted, anything else as "<name> connected".
- **Browsing.** Names come from `read_dir` below the mount point and
  symlinks are never followed, so Files can't reach anything off the drive.
  Hidden files and OS bookkeeping folders (`System Volume Information`,
  `$RECYCLE.BIN`, `lost+found`, ...) are not listed.

## Why

Read-only because nothing on the box writes to drives yet, and a stick
pulled out without ejecting then can't be corrupted; it also makes "eject"
unnecessary. The one exception is saving a backup (decision 0056): devd
makes the drive writable for that copy only, then read-only again. Excluding by "what the system mounted" works for every layout
we ship: the PC boards' disk image (EFI, root and data partitions on one
disk: the internal NVMe or SATA disk, or the USB stick the box boots from)
and QEMU (root and data on separate virtio disks), without hard-coding
device names.

Discs in optical drives (USB or SATA) are drives too: UDF and ISO 9660,
mounted the same way, with eject (decision 0033).

## Not done

Opening photos: there is no viewer yet (videos and music play, decision
0003). SD card readers (MMC, Realtek PCIe readers) aren't in the kernels
yet.
