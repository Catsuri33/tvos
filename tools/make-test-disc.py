#!/usr/bin/env python3
"""A Blu-ray disc image for testing the DVD/Blu-ray app: unencrypted, no
menus (no BD-J, an HDMV index), the UDF 2.60 filesystem real discs have
(with an ISO 9660 bridge).

    uv run --with pycdlib tools/make-test-disc.py <out.iso> [<bdmv-dir>]

Needs ffmpeg (libx264, ac3) and pycdlib (the UDF image). <bdmv-dir>: also
keep the disc's files there (a folder libbluray reads as a disc).

What is on it:
  - the film, playlist 00800 -> clip 00001: 64 s, 1280x720 at 24000/1001,
    H.264, two AC-3 tracks (English 440 Hz, French 660 Hz), a chapter
    every 16 s. Languages are only in the playlist, as on real discs (the
    transport stream has none);
  - a trailer, playlist 00001 -> clip 00002: 8 s.
"""
import sys

if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)

import os
import shutil
import struct
import subprocess
import sys
import tempfile

PMT_PID = 0x0100
VIDEO_PID = 0x1011
AUDIO_PIDS = [0x1100, 0x1101]


def u8(v):
    return struct.pack(">B", v)


def u16(v):
    return struct.pack(">H", v)


def u32(v):
    return struct.pack(">I", v)


# ------------------------------------------------------------------ files --


def index_bdmv():
    """index.bdmv: no first play, no top menu, one HDMV movie title."""
    app_info = u32(34) + bytes(34)
    indexes_start = 40 + len(app_info)
    none = u32(1 << 30) + u16(0) + u16(0xFFFF) + u32(0)  # HDMV, no object
    title = u32(1 << 30) + u16(0) + u16(0) + u32(0)  # HDMV movie, object 0
    body = none + none + u16(1) + title
    return b"INDX0200" + u32(indexes_start) + u32(0) + bytes(24) + app_info + u32(len(body)) + body


def movie_object_bdmv():
    """MovieObject.bdmv: one object, no commands."""
    objects = u32(0) + u16(1) + u16(0) + u16(0)
    return b"MOBJ0200" + u32(0) + bytes(28) + u32(len(objects)) + objects


def stream(pid, attr):
    entry = u8(1) + u16(pid) + bytes(6)
    return u8(len(entry)) + entry + u8(len(attr)) + attr


def video_attr():
    # H.264, 720p (format 5), 23.976 (rate 1).
    return u8(0x1B) + u8((5 << 4) | 1) + bytes(3)


def audio_attr(lang):
    # AC-3, stereo (format 3), 48 kHz (rate 1).
    return u8(0x81) + u8((3 << 4) | 1) + lang.encode()


def mpls(clip, duration_s, chapters_s, langs):
    """A playlist of one clip, its chapters as entry marks. Times are in
    45 kHz."""
    stn_streams = stream(VIDEO_PID, video_attr())
    for pid, lang in zip(AUDIO_PIDS, langs):
        stn_streams += stream(pid, audio_attr(lang))
    stn_body = bytes(2) + bytes([1, len(langs), 0, 0, 0, 0, 0, 0]) + bytes(4) + stn_streams
    stn = u16(len(stn_body)) + stn_body
    out_time = int(duration_s * 45000)
    item_body = (
        clip.encode()
        + b"M2TS"
        + u16(1)  # not multi-angle, connection condition 1
        + u8(0)  # STC id
        + u32(0)
        + u32(out_time)
        + bytes(8)  # UO mask
        + u8(0)  # random access
        + u8(0)  # still mode
        + u16(0)
        + stn
    )
    item = u16(len(item_body)) + item_body
    playlist_body = bytes(2) + u16(1) + u16(0) + item
    playlist = u32(len(playlist_body)) + playlist_body
    marks_body = u16(len(chapters_s))
    for t in chapters_s:
        marks_body += u8(0) + u8(1) + u16(0) + u32(int(t * 45000)) + u16(0xFFFF) + u32(0)
    marks = u32(len(marks_body)) + marks_body
    app_info_body = u8(0) + u8(1) + u16(0) + bytes(8) + u16(0)
    app_info = u32(len(app_info_body)) + app_info_body
    list_pos = 40 + len(app_info)
    mark_pos = list_pos + len(playlist)
    header = b"MPLS0200" + u32(list_pos) + u32(mark_pos) + u32(0) + bytes(20)
    return header + app_info + playlist + marks


def prog_stream(pid, body):
    # The attributes, then 12 bytes of ISRC.
    attr = body + bytes(12)
    return u16(pid) + u8(len(attr)) + attr


def clpi(m2ts_size, duration_s, langs):
    """Clip information: its streams; no EP map (nothing here seeks with
    it)."""
    packets = m2ts_size // 192
    clip_body = u16(0) + u8(1) + u8(1) + u32(0) + u32(6_000_000) + u32(packets) + bytes(128) + u16(0)
    clip_info = u32(len(clip_body)) + clip_body
    end = int(duration_s * 45000)
    seq_body = u8(0) + u8(1) + u32(0) + u8(1) + u8(0) + u16(VIDEO_PID) + u32(0) + u32(0) + u32(end)
    seq = u32(len(seq_body)) + seq_body
    streams = prog_stream(VIDEO_PID, u8(0x1B) + u8((5 << 4) | 1) + u8(3 << 4) + bytes(2))
    for pid, lang in zip(AUDIO_PIDS, langs):
        streams += prog_stream(pid, audio_attr(lang))
    prog_body = u8(0) + u8(1) + u32(0) + u16(PMT_PID) + u8(1 + len(langs)) + u8(0) + streams
    prog = u32(len(prog_body)) + prog_body
    cpi = u32(0)
    marks = u32(0)
    seq_at = 40 + len(clip_info)
    prog_at = seq_at + len(seq)
    cpi_at = prog_at + len(prog)
    marks_at = cpi_at + len(cpi)
    header = b"HDMV0200" + u32(seq_at) + u32(prog_at) + u32(cpi_at) + u32(marks_at) + u32(0) + bytes(12)
    return header + clip_info + seq + prog + cpi + marks


def m2ts(out, duration_s, freqs):
    """H.264 and AC-3 in a BDAV transport stream (192-byte packets), the
    PIDs a disc uses, no language descriptors."""
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi",
           "-i", f"testsrc2=size=1280x720:rate=24000/1001:duration={duration_s}"]
    for f in freqs:
        cmd += ["-f", "lavfi", "-i", f"sine=frequency={f}:beep_factor=2:duration={duration_s}"]
    for i in range(len(freqs) + 1):
        cmd += ["-map", str(i)]
    cmd += ["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
            "-x264-params", "keyint=24:bluray-compat=1", "-b:v", "3M",
            "-c:a", "ac3", "-b:a", "192k", "-ac", "2", "-ar", "48000",
            "-streamid", f"0:{VIDEO_PID}"]
    for i, pid in enumerate(AUDIO_PIDS[: len(freqs)]):
        cmd += ["-streamid", f"{i + 1}:{pid}"]
    cmd += ["-f", "mpegts", "-mpegts_m2ts_mode", "1", "-mpegts_pmt_start_pid", str(PMT_PID),
            "-t", str(duration_s), out]
    subprocess.run(cmd, check=True)


def build_bdmv(root):
    bdmv = os.path.join(root, "BDMV")
    for d in ["PLAYLIST", "CLIPINF", "STREAM", "AUXDATA", "BDJO", "JAR", "META", "BACKUP"]:
        os.makedirs(os.path.join(bdmv, d), exist_ok=True)
    os.makedirs(os.path.join(root, "CERTIFICATE"), exist_ok=True)
    langs = ["eng", "fra"]
    titles = [
        # (playlist, clip, seconds, chapters, audio tone per language)
        ("00800", "00001", 64, [0, 16, 32, 48], [440, 660]),
        ("00001", "00002", 8, [0], [880]),
    ]
    for playlist, clip, secs, chapters, freqs in titles:
        ts = os.path.join(bdmv, "STREAM", clip + ".m2ts")
        m2ts(ts, secs, freqs)
        tl = langs[: len(freqs)]
        with open(os.path.join(bdmv, "CLIPINF", clip + ".clpi"), "wb") as f:
            f.write(clpi(os.path.getsize(ts), secs, tl))
        with open(os.path.join(bdmv, "PLAYLIST", playlist + ".mpls"), "wb") as f:
            f.write(mpls(clip, secs, chapters, tl))
    for name, data in [("index.bdmv", index_bdmv()), ("MovieObject.bdmv", movie_object_bdmv())]:
        with open(os.path.join(bdmv, name), "wb") as f:
            f.write(data)
    # The backups real discs carry next to each file.
    for name in ["index.bdmv", "MovieObject.bdmv"]:
        shutil.copy(os.path.join(bdmv, name), os.path.join(bdmv, "BACKUP", name))
    for d in ["PLAYLIST", "CLIPINF"]:
        shutil.copytree(os.path.join(bdmv, d), os.path.join(bdmv, "BACKUP", d))


def build_iso(root, out, label):
    import pycdlib

    iso = pycdlib.PyCdlib()
    # ISO 9660:1999 (long names) as the bridge, UDF 2.60 what readers use.
    iso.new(interchange_level=4, udf="2.60", vol_ident=label)
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames.sort()
        rel = os.path.relpath(dirpath, root)
        if rel != ".":
            p = "/" + rel.replace(os.sep, "/")
            iso.add_directory(iso_path=p.upper(), udf_path=p)
        for name in sorted(filenames):
            p = "/" + os.path.normpath(os.path.join(rel, name)).replace(os.sep, "/")
            iso.add_file(os.path.join(dirpath, name), iso_path=p.upper(), udf_path=p)
    iso.write(out)
    iso.close()


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    out = sys.argv[1]
    keep = sys.argv[2] if len(sys.argv) == 3 else None
    with tempfile.TemporaryDirectory() as tmp:
        root = keep or os.path.join(tmp, "disc")
        if keep and os.path.exists(keep):
            shutil.rmtree(keep)
        build_bdmv(root)
        build_iso(root, out, "MATTE_TEST_FILM")


if __name__ == "__main__":
    main()
