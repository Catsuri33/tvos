#!/usr/bin/env python3
"""Draw the Matte logo files into brand/ (docs/brand.md explains them).

The mark and the wordmark are geometry, not type: every letter is a solid
block with windows cut into it, on one grid (x-height 24 units, bands and
stems 4 to 6 units, outer corners rounded at 7, terminals cut square).
Rerun this after changing a shape; the SVGs it writes are committed.

    tools/brand.py            # write brand/*.svg
    tools/brand.py --png      # also brand/png/*.png (needs ImageMagick)
"""

import argparse
import pathlib
import shutil
import subprocess

# The palette (docs/brand.md). Graphite and Chalk are the two grounds.
GRAPHITE = "#0E0D0C"
CHALK = "#F2EEE7"
CLAY = "#E07A4F"

# Each glyph: (advance width, SVG path on the 24-unit x-height grid, y down,
# baseline at y = 24). Holes are drawn the other way round and the files use
# fill-rule evenodd, so either rule fills them right.
M = (24, "M0 24V7A7 7 0 0 1 7 0H17A7 7 0 0 1 24 7V24H20V9A3 3 0 0 0 14 9V24H10V9A3 3 0 0 0 4 9V24Z")
A = (20, "M7 0H20V24H7A7 7 0 0 1 0 17V7A7 7 0 0 1 7 0Z"
         "M7 6A3 3 0 0 0 4 9V15A3 3 0 0 0 7 18H16V6Z")
# t: the crossbar runs the full advance, so two t's share one bar (the
# signature of the wordmark). The ascender rises 8 units over the x-height.
T = (12, "M3 -8H7V0H12V4H7V17A3 3 0 0 0 10 20H12V24H10A7 7 0 0 1 3 17V4H0V0H3Z")
E = (22, "M7 0H15A7 7 0 0 1 22 7V16H4V17A3 3 0 0 0 7 20H22V24H7A7 7 0 0 1 0 17V7A7 7 0 0 1 7 0Z"
         "M6 6A2 2 0 0 0 4 8V12H18V8A2 2 0 0 0 16 6Z")

# Space after each letter of "matte"; 0 joins the two t's.
WORD = [(M, 3), (A, 3), (T, 0), (T, 3), (E, 0)]
TOP = -8  # the t's ascender
HEIGHT = 24 - TOP


def word_paths():
    x, out = 0, []
    for (adv, d), gap in WORD:
        out.append(f'<path transform="translate({x} 0)" d="{d}"/>')
        x += adv + gap
    return x, out


def svg(view, body, fill, ground=None, title="Matte"):
    vx, vy, vw, vh = view
    bg = f'<rect x="{vx}" y="{vy}" width="{vw}" height="{vh}" fill="{ground}"/>' if ground else ""
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vx} {vy} {vw} {vh}" role="img">'
        f"<title>{title}</title>{bg}"
        f'<g fill="{fill}" fill-rule="evenodd">{"".join(body)}</g></svg>\n'
    )


def files():
    out = {}
    pad = 6
    # The mark alone: the m, in a square with a margin of a quarter.
    mark = [f'<path d="{M[1]}"/>']
    for name, fill in [("mark", GRAPHITE), ("mark-chalk", CHALK), ("mark-clay", CLAY)]:
        out[f"{name}.svg"] = svg((-pad, -pad, 24 + 2 * pad, 24 + 2 * pad), mark, fill)
    # The app icon: the Chalk mark on a Clay tile.
    out["icon.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" role="img"><title>Matte</title>'
        f'<rect width="48" height="48" rx="11" fill="{CLAY}"/>'
        f'<path transform="translate(12 12)" fill="{CHALK}" d="{M[1]}"/></svg>\n'
    )
    # The wordmark.
    w, word = word_paths()
    view = (-pad, TOP - pad, w + 2 * pad, HEIGHT + 2 * pad)
    for name, fill in [("wordmark", GRAPHITE), ("wordmark-chalk", CHALK)]:
        out[f"{name}.svg"] = svg(view, word, fill)
    # The banner: the wordmark on its ground, with Clay's full stop.
    dot = f'<rect x="{w + 3}" y="18" width="6" height="6" rx="1.5" fill="{CLAY}"/>'
    bw = w + 9
    for name, fill, ground in [("banner", GRAPHITE, CHALK), ("banner-dark", CHALK, GRAPHITE)]:
        out[f"{name}.svg"] = svg((-40, TOP - 24, bw + 80, HEIGHT + 48), word + [dot], fill, ground)
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--png", action="store_true", help="also render PNGs into brand/png/ with ImageMagick")
    args = p.parse_args()
    root = pathlib.Path(__file__).resolve().parent.parent / "brand"
    root.mkdir(exist_ok=True)
    for name, text in files().items():
        (root / name).write_text(text)
        print(root / name)
    if args.png:
        magick = shutil.which("magick") or shutil.which("convert")
        if not magick:
            raise SystemExit("--png needs ImageMagick")
        (root / "png").mkdir(exist_ok=True)
        for name, size in [("icon", 512), ("mark", 512), ("banner", 1600), ("banner-dark", 1600)]:
            dst = root / "png" / f"{name}.png"
            subprocess.run([magick, "-background", "none", "-density", "1200", str(root / f"{name}.svg"),
                            "-resize", f"{size}x", str(dst)], check=True)
            print(dst)


if __name__ == "__main__":
    main()
