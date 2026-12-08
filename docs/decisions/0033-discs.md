# 0033: DVDs and Blu-rays

**Decision.** A system app, DVD/Blu-ray (`matte.discs`, `src/apps/discs`),
plays DVD-Video and Blu-ray discs with the system's player. It reads discs
through `matte-disc` (`src/lib/disc`), a small C layer over libdvdread and
libbluray. Discs without copy protection play. Menus aren't supported: a
title is played as it is.

## The drive and the disc

- **Kernel.** Every board has the SCSI CD-ROM driver (`BLK_DEV_SR`), UDF
  and ISO 9660 with Joliet names (`board/common/linux.fragment`). A USB
  drive comes through usb-storage, and a SATA drive through AHCI on the PC
  boards.
- **Mounting.** devd treats a disc like any drive (decision 0008): it
  mounts the disc read-only under `/run/media/srN` and lists it as a
  volume, with `optical` set. UDF is recognised before ISO 9660, because a
  DVD carries both and UDF has the long names. Its label is the logical
  volume identifier, which other systems show.
- **Discs going in and out.** Most drives don't announce it (only SATA
  drives with asynchronous notification do). So devd has the kernel poll
  each optical drive every 2 s (`/sys/block/srN/events_poll_msecs`). The
  kernel then sends the uevent and devd still only waits for uevents
  (decision 0020).
- **Eject.** The app's Eject asks devd (`DevRequest::Eject`), which
  unmounts the disc and opens the tray. The kernel keeps the tray locked
  while a disc is mounted. The drive's own button then sends an eject
  request (`DISK_EJECT_REQUEST`), which devd handles in the same way. If
  something still reads the disc, it stays in, and the shell says why.
  devd turns off the kernel's tray autoclose (`dev.cdrom.autoclose`):
  otherwise, probing the drive right after an eject would close the tray
  and pull the disc back in. Only the viewer closes a tray. A drive also
  reports a change the first time it is asked; the same disc, still
  there, stays mounted.

## Playing

- **What is a video disc.** A Blu-ray has `BDMV/index.bdmv` and a DVD has
  `VIDEO_TS/VIDEO_TS.IFO`, in any case. A copy of a disc on a USB drive
  counts too, and shows in the app next to the discs.
- **Titles.** The app shows the main title as Play: the longest title on a
  DVD, and libbluray's pick on a Blu-ray. The other titles of 10 s or more
  are listed below it. The disc's chapters go to the player's Chapters
  button. Where the viewer stopped is kept per disc, keyed on the disc
  rather than the drive: label, title and length. Play resumes there, and
  Play from the beginning doesn't.
- **What the player reads.** The app asks the player to play
  `dvd:///run/media/sr0?title=1` or `bluray:///run/media/sr0?title=800`.
  The player opens the title as one stream of bytes through
  `matte_av::Source`, as it does with a server's files. On a DVD those are
  the program chain's cells (MPEG-PS); in an angle block, only the first
  angle's cells are read. On a Blu-ray they are the playlist's clips one
  after the other (M2TS), each read through libbluray's
  `bd_open_file_dec`. FFmpeg demuxes the stream, and seeking is exact,
  because every byte position maps to the disc.
- **What the streams don't say.** Neither MPEG stream names its tracks'
  languages, and neither knows its length for sure. These come from the
  disc's tables: the IFO and the playlist. The source passes them to FFmpeg
  as the stream's metadata (`Source::describe`), so the track choice by
  language (decision 0003) works. The same goes for a DVD's subpicture
  colours.

## Copy protection

Matte ships no descrambler. libdvdread is built without libdvdcss
(`external/package/libdvdread-nocss`); Buildroot's own package links it
in. libaacs and libbdplus aren't in the image. Both libraries load these
at run time when they are on the system: libdvdread loads
`libdvdcss.so.2`, and libbluray loads `libaacs.so.0` and `libbdplus.so.0`.
Supporting protected discs therefore needs no change to the app or the
player, only those libraries (and, for AACS, its keys).

Until then, a protected disc is recognised and the app says it can't be
played: libbluray reports AACS or BD+ without a library to undo it, and on
a DVD the first sectors of its main title are scrambled (CSS). The player
refuses such a disc too.

## Why

- **The libraries rather than FFmpeg's.** The Buildroot FFmpeg (6.1) has
  no DVD demuxer, and its `bluray:` protocol reads through libbluray's
  playback and seeks to the nearest entry point, not to a byte. The
  libraries also give titles, chapters and languages, which the app needs
  before anything plays. They are also where decryption and menus
  (libdvdnav, HDMV) plug in later.
- **Mounted, not read raw.** devd already owns drives. A mounted disc also
  shows in Files: a data DVD's files play there. Both libraries read a
  mounted disc's files, and find the drive from the mount when a
  descrambler needs it.
- **Polling in the kernel.** Without it, a disc going in is never seen on
  most drives. The kernel asks the drive (TEST UNIT READY) every 2 s,
  which costs nothing noticeable, and devd itself still never polls.

## Not done

- **Menus** (DVD VM, HDMV, BD-J): Play plays the main title.
- **Angles** other than the first, and a DVD title spread over several
  program chains (only its first is played).
- **Timestamps that start over**: a Blu-ray playlist of several clips, or
  DVD cells from different VOBs. The player follows one timeline, so such
  a title may jump when it crosses into the next clip. Most films are one
  clip.
- **Blu-ray text subtitles** (a sub-path), picture-in-picture, secondary
  audio, 3D.
- **Audio CDs**: since decision 0061, the same app (now CD/DVD/Blu-ray) plays
  them with the music player.
