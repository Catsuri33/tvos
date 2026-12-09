#!/usr/bin/env python3
"""Banners (16:9) and icons (square) for the system's apps and the example
app: the app's colour, a subtle gradient of it (same hue, a little lighter
at the top, a little darker at the bottom), and its glyph (the design
system's, theme.slint) in white, stroked as the UI strokes icons (width =
size / 12 on the 24-unit grid).

    tools/app-art.py        # from the repository's root; needs rsvg-convert

Writes banner.svg/png and icon.svg/png next to each app's app.toml.
"""
import sys

if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)

import colorsys
import os
import subprocess

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")

GLYPHS = {
    "folder": "M3 7a2 2 0 0 1 2 -2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2z",
    "gear": "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z",
    # A shopping bag: the App Store.
    "bag": "M5 7h14v12a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2zM8.5 10.5V6.5a3.5 3.5 0 0 1 7 0v4",
    # A disc: the DVD/Blu-ray app.
    "disc": "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M10 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M6.5 12a5.5 5.5 0 0 1 5.5 -5.5",
    # A screen: the TV app.
    "tv": "M4 7h16a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2zM17 2l-5 5-5-5",
    # Waves from a point: IPTV, channels from a playlist.
    "broadcast": "M4.9 19.1a10 10 0 0 1 0 -14.2M7.8 16.2a6 6 0 0 1 0 -8.4M16.2 7.8a6 6 0 0 1 0 8.4M19.1 4.9a10 10 0 0 1 0 14.2M10 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0",
    "smile": "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M8 14.5c1 1.33 2.33 2 4 2s3 -.67 4 -2M9 9.5h.01M15 9.5h.01",
}

APPS = [
    # (folder, colour, glyph)
    ("src/apps/files", "#1E7A50", "folder"),
    ("src/apps/settings", "#3A404A", "gear"),
    ("src/apps/store", "#2B6CB0", "bag"),
    ("src/apps/discs", "#8C3A55", "disc"),
    ("src/apps/tv", "#B8432F", "tv"),
    ("src/apps/iptv", "#2C7484", "broadcast"),
    ("examples/hello", "#6A4BC4", "smile"),
]


def shade(hex_colour, dl):
    """The same colour, its lightness moved by `dl` (HSL, 0..1)."""
    r, g, b = (int(hex_colour[i : i + 2], 16) / 255 for i in (1, 3, 5))
    h, l, s = colorsys.rgb_to_hls(r, g, b)
    r, g, b = colorsys.hls_to_rgb(h, min(max(l + dl, 0), 1), s)
    return "#%02X%02X%02X" % tuple(round(v * 255) for v in (r, g, b))


def svg(w, h, colour, glyph, glyph_px):
    s = glyph_px / 24
    x, y = (w - glyph_px) / 2, (h - glyph_px) / 2
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
  <defs>
    <linearGradient id="g" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="{shade(colour, 0.06)}"/>
      <stop offset="1" stop-color="{shade(colour, -0.04)}"/>
    </linearGradient>
  </defs>
  <rect width="{w}" height="{h}" fill="url(#g)"/>
  <g transform="translate({x} {y}) scale({s})" fill="none" stroke="#FFFFFF"
     stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
    <path d="{GLYPHS[glyph]}"/>
  </g>
</svg>
"""


for folder, colour, glyph in APPS:
    d = os.path.join(ROOT, folder)
    # The banner: the glyph as on today's tiles (44 px on a 117 px tile).
    for name, (w, h, g) in {
        "banner": (1280, 720, 720 * 44 / 117),
        "icon": (512, 512, 300),
    }.items():
        src = os.path.join(d, f"{name}.svg")
        with open(src, "w") as f:
            f.write(svg(w, h, colour, glyph, g))
        subprocess.run(
            ["rsvg-convert", "-w", str(w), "-h", str(h), "-o", os.path.join(d, f"{name}.png"), src],
            check=True,
        )
        print(os.path.join(folder, f"{name}.png"))
