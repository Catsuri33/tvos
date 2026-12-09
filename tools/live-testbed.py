#!/usr/bin/env python3
"""Live TV's testbed (decision 0034): two channels and their guide, served
over HTTP as an IPTV service does, for tools/qemu-smoke.py (the VM reaches
the host at 10.0.2.2) or a desktop run.

    tools/live-testbed.py <dir> [port]     # port 8099

Makes, in <dir> (once): one.ts and two.ts (two minutes each, H.264 + AAC,
their headers at every keyframe as a broadcast's), two logos; and at each
start guide.xml, its programmes around now. The .ts files are sent at
their own pace with no length, as a live channel is; everything else is
sent as a file. tools/make-test-drive.sh's Channels.m3u lists them.

Needs ffmpeg with libx264.
"""
import sys

if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)

import http.server
import os
import subprocess
import sys
import time

DIR = sys.argv[1]
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 8099
SECS = 120


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *args], check=True)


def make():
    os.makedirs(DIR, exist_ok=True)
    for name, src, tone, offset in (
        ("one", "testsrc2", 440, 1000),
        ("two", "smptehdbars", 660, 5000),
    ):
        path = os.path.join(DIR, name + ".ts")
        if not os.path.exists(path):
            ffmpeg("-f", "lavfi", "-i", f"{src}=size=640x360:rate=25:duration={SECS}",
                   "-f", "lavfi", "-i", f"sine=frequency={tone}:duration={SECS}",
                   "-c:v", "libx264", "-preset", "veryfast", "-g", "50", "-pix_fmt", "yuv420p",
                   "-x264-params", "repeat-headers=1", "-c:a", "aac", "-ac", "2",
                   "-output_ts_offset", str(offset), "-f", "mpegts", path)
    for name, colour in (("logo1", "0x1E88E5"), ("logo2", "0xE53935")):
        path = os.path.join(DIR, name + ".png")
        if not os.path.exists(path):
            ffmpeg("-f", "lavfi", "-i", f"color=c={colour}:size=320x180", "-frames:v", "1", path)
    # The guide: half-hour-aligned programmes from an hour ago.
    now = int(time.time())
    base = now - now % 1800 - 3600

    def t(x):
        return time.strftime("%Y%m%d%H%M%S +0000", time.gmtime(x))

    progs = []
    for ch, titles in (("one", ["Morning Coast", "Lunch Hour", "Afternoon Film", "Evening News"]),
                       ("two", ["Headlines", "World Report", "Business", "Sport Tonight"])):
        s = base
        for i in range(16):
            length = [45, 60, 30, 90][i % 4] * 60
            title = titles[i % 4]
            progs.append(
                f'<programme start="{t(s)}" stop="{t(s + length)}" channel="{ch}">'
                f"<title>{title}</title><desc>About {title}.</desc>"
                f'<episode-num system="xmltv_ns">0.{i}.</episode-num></programme>')
            s += length
    with open(os.path.join(DIR, "guide.xml"), "w") as f:
        f.write('<?xml version="1.0" encoding="UTF-8"?><tv>'
                '<channel id="one"><display-name>Test One</display-name></channel>'
                '<channel id="two"><display-name>Test Two</display-name></channel>'
                + "".join(progs) + "</tv>")


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=DIR, **k)

    def log_message(self, fmt, *args):
        sys.stderr.write("live-testbed: " + (fmt % args) + "\n")

    def do_GET(self):
        if not self.path.endswith(".ts"):
            return super().do_GET()
        try:
            with open(os.path.join(DIR, os.path.basename(self.path)), "rb") as f:
                data = f.read()
        except OSError:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "video/mp2t")
        self.send_header("Connection", "close")
        self.end_headers()
        rate = len(data) / SECS
        chunk = int(rate / 10) // 188 * 188
        start = time.monotonic()
        try:
            # A second at once, as a server's buffer gives, then its pace.
            at = chunk * 10
            self.wfile.write(data[:at])
            while at < len(data):
                self.wfile.write(data[at:at + chunk])
                at += chunk
                delay = start + at / rate - 1.0 - time.monotonic()
                if delay > 0:
                    time.sleep(delay)
        except (BrokenPipeError, ConnectionResetError):
            pass


make()
print(f"live-testbed: serving {DIR} on 127.0.0.1:{PORT}", flush=True)
http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
