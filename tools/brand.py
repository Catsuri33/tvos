#!/usr/bin/env python3
"""Draw the Matte logo files into brand/ and the Slint brand components.

The glyph and the wordmark are geometry, not type (docs/brand.md):

- the wordmark: every letter a solid block with windows cut into it, on
  one grid (x-height 24 units, stems 5.25, horizontals 4.5, outer corners
  6.5, square terminals), the two t's sharing one crossbar;
- the glyph: a cabochon, a polished stone with no facets, and the one
  highlight the light leaves on it.

Rerun it after changing a parameter; the files it writes are committed.

    tools/brand.py            # write brand/*.svg and src/lib/app/ui/brand.slint
    tools/brand.py --png      # also brand/png/*.png (needs ImageMagick)
"""

import argparse
import pathlib
import shutil
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent

# The palette (docs/brand.md). Graphite and Chalk are the two grounds;
# Sky is the accent on Graphite, Cobalt stands in for it on Chalk.
GRAPHITE = "#0E0D0C"
CHALK = "#F2EEE7"
SKY = "#7AB8FF"
COBALT = "#1F5FAF"

# The wordmark's grid, in units of a 24-unit x-height.
S = 5.25        # stem: every upright
H = 4.5         # horizontal band: optically thinner than a stem
R = 6.5         # outer corner radius
RI = 2.25       # inner corner radius
M_COUNTER = 5.5 # the m's two windows
A_WIDTH = 20.5
T_WIDTH, T_STEM_X, ASCENDER, T_SLANT = 13, 3.75, 9, 2.5
E_WIDTH, E_EYE = 22, 6
GAPS = [3.6, 2.6, 0, 3.2]  # after m, a, t, t: by eye, 0 joins the t's
DOT, DOT_GAP = 5.25, 2.6   # the full stop: one stem square

# The glyph, on a 48-unit square: the stone is a pill G_W by G_H, centred;
# the highlight is a band G_BAND thick, an arc of the ellipse G_RX by G_RY
# centred on the stone, from G_FROM to G_TO degrees (0 is right, 90 down).
G_W, G_H = 38, 30
G_RX, G_RY, G_BAND = 11.5, 8.5, 4.2
G_FROM, G_TO = 196, 262

# The lockup, in wordmark units: the stone is LOCK_STONE tall, centred on
# the x-height, LOCK_GAP before the m.
LOCK_STONE, LOCK_GAP = 28, 9


def f(v):
    s = f"{v:.2f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def p(*parts):
    return " ".join(x if isinstance(x, str) else f(x) for x in parts)


def glyph_m():
    c, ri = M_COUNTER, M_COUNTER / 2
    w = 3 * S + 2 * c
    y = H + ri
    return w, p("M0 24V", R, "A", R, R, "0 0 1", R, "0H", w - R, "A", R, R, "0 0 1", w, R,
                "V24H", w - S, "V", y, "A", ri, ri, "0 0 0", w - S - c, y, "V24H", S + c, "V", y,
                "A", ri, ri, "0 0 0", S, y, "V24Z")


def glyph_a():
    w = A_WIDTH
    out = p("M", R, "0H", w - R, "A", R, R, "0 0 1", w, R, "V24H", R,
            "A", R, R, "0 0 1 0", 24 - R, "V", R, "A", R, R, "0 0 1", R, "0Z")
    x0, x1, y0, y1, r2 = S, w - S, H, 24 - H, R - S
    hole = p("M", x0 + RI, y0, "A", RI, RI, "0 0 0", x0, y0 + RI, "V", y1 - RI, "A", RI, RI, "0 0 0",
             x0 + RI, y1, "H", x1, "V", y0 + r2, "A", r2, r2, "0 0 0", x1 - r2, y0, "Z")
    return w, out + hole


def glyph_t():
    x, o = T_STEM_X, 0.25  # o: the crossbar overlaps, so two t's join without a seam
    return T_WIDTH, p("M", x, -ASCENDER + T_SLANT, "L", x + S, -ASCENDER, "V0H", T_WIDTH + o, "V", H,
                      "H", x + S, "V", 24 - H - RI, "A", RI, RI, "0 0 0", x + S + RI, 24 - H,
                      "H", T_WIDTH, "V24H", x + R, "A", R, R, "0 0 1", x, 24 - R, "V", H,
                      "H", -o, "V0H", x, "Z")


def glyph_e():
    w = E_WIDTH
    bar = H + E_EYE
    slot = bar + H
    out = p("M", R, "0H", w - R, "A", R, R, "0 0 1", w, R, "V", slot, "H", S,
            "V", 24 - H - RI, "A", RI, RI, "0 0 0", S + RI, 24 - H, "H", w, "V24H", R,
            "A", R, R, "0 0 1 0", 24 - R, "V", R, "A", R, R, "0 0 1", R, "0Z")
    r = min(RI, E_EYE / 2)
    hole = p("M", S + r, H, "A", r, r, "0 0 0", S, H + r, "V", bar, "H", w - S, "V", H + r,
             "A", r, r, "0 0 0", w - S - r, H, "Z")
    return w, out + hole


def letters():
    """[(x, width, path)] of "matte", and where the full stop goes."""
    x, out = 0, []
    for i, (w, d) in enumerate([glyph_m(), glyph_a(), glyph_t(), glyph_t(), glyph_e()]):
        out.append((x, w, d))
        x += w + (GAPS[i] if i < 4 else 0)
    return out, x + DOT_GAP


def glyph_paths():
    """(stone, highlight) of the glyph, on 0..48, both filled shapes."""
    import math
    x0, y0, r = 24 - G_W / 2, 24 - G_H / 2, G_H / 2
    stone = p("M", x0 + r, y0, "H", x0 + G_W - r, "A", r, r, "0 0 1", x0 + G_W - r, y0 + G_H,
              "H", x0 + r, "A", r, r, "0 0 1", x0 + r, y0, "Z")
    h = G_BAND / 2

    def pt(rx, ry, a):
        return 24 + rx * math.cos(math.radians(a)), 24 + ry * math.sin(math.radians(a))

    (ox0, oy0), (ox1, oy1) = pt(G_RX + h, G_RY + h, G_FROM), pt(G_RX + h, G_RY + h, G_TO)
    (ix0, iy0), (ix1, iy1) = pt(G_RX - h, G_RY - h, G_FROM), pt(G_RX - h, G_RY - h, G_TO)
    c0 = math.dist((ox0, oy0), (ix0, iy0)) / 2
    c1 = math.dist((ox1, oy1), (ix1, iy1)) / 2
    light = p("M", ox0, oy0, "A", G_RX + h, G_RY + h, "0 0 1", ox1, oy1, "A", c1, c1, "0 0 1", ix1, iy1,
              "A", G_RX - h, G_RY - h, "0 0 0", ix0, iy0, "A", c0, c0, "0 0 1", ox0, oy0, "Z")
    return stone, light


def lock_geometry():
    """(scale of the glyph, its box's x and y, the wordmark's x), in wordmark
    units, y from the top of the ascender."""
    k = LOCK_STONE / G_H
    gx = -(24 - G_W / 2) * k
    gy = ASCENDER + 12 - 24 * k
    return k, gx, gy, G_W * k + LOCK_GAP


# ---- SVG files -------------------------------------------------------------

def svg(view, body, title="Matte"):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{" ".join(f(v) for v in view)}" role="img">'
            f"<title>{title}</title>{body}</svg>\n")


def word_body(ink, accent, dot=True):
    ls, end = letters()
    body = "".join(f'<path transform="translate({f(x)} 0)" d="{d}"/>' for x, _, d in ls)
    body = f'<g fill="{ink}" fill-rule="evenodd">{body}</g>'
    if dot:
        body += f'<rect x="{f(end)}" y="{f(24 - DOT)}" width="{f(DOT)}" height="{f(DOT)}" rx="{f(DOT / 4)}" fill="{accent}"/>'
    return body, end + (DOT if dot else -DOT_GAP)


def glyph_body(ink, accent):
    stone, light = glyph_paths()
    if accent == ink:
        # One colour: the highlight is cut out of the stone.
        return f'<path fill="{ink}" fill-rule="evenodd" d="{stone}{light}"/>'
    return f'<path fill="{ink}" d="{stone}"/><path fill="{accent}" d="{light}"/>'


def files():
    out = {}
    # The glyph, with a sixth of its size as clear space.
    for name, ink, acc in [("glyph", CHALK, SKY), ("glyph-light", GRAPHITE, COBALT),
                           ("glyph-mono", GRAPHITE, GRAPHITE), ("glyph-mono-chalk", CHALK, CHALK)]:
        out[f"{name}.svg"] = svg((-8, -8, 64, 64), glyph_body(ink, acc))
    # The app icon: the glyph on a Graphite tile.
    out["icon.svg"] = svg((0, 0, 48, 48), f'<rect width="48" height="48" rx="11" fill="{GRAPHITE}"/>'
                          f'<g transform="translate(9.6 9.6) scale(0.6)">{glyph_body(CHALK, SKY)}</g>')
    # The wordmark.
    pad = 8
    for name, ink, acc, dot in [("wordmark", GRAPHITE, COBALT, True), ("wordmark-chalk", CHALK, SKY, True),
                                ("wordmark-plain", GRAPHITE, COBALT, False)]:
        body, w = word_body(ink, acc, dot)
        out[f"{name}.svg"] = svg((-pad, -ASCENDER - pad, w + 2 * pad, 24 + ASCENDER + 2 * pad), body)
    # The lockup (lock_geometry); the banners put it on its ground.
    for name, ink, acc, ground in [("banner", GRAPHITE, COBALT, CHALK), ("banner-dark", CHALK, SKY, GRAPHITE),
                                   ("lockup", GRAPHITE, COBALT, None), ("lockup-chalk", CHALK, SKY, None)]:
        k, gx, gy, wx = lock_geometry()
        h = 24 + ASCENDER
        body, w = word_body(ink, acc)
        lock = (f'<g transform="translate({f(gx)} {f(gy - ASCENDER)}) scale({f(k)})">{glyph_body(ink, acc)}</g>'
                f'<g transform="translate({f(wx)} 0)">{body}</g>')
        total = wx + w
        if ground:
            bg = f'<rect x="-40" y="{f(-ASCENDER - 28)}" width="{f(total + 80)}" height="{f(h + 56)}" fill="{ground}"/>'
            out[f"{name}.svg"] = svg((-40, -ASCENDER - 28, total + 80, h + 56), bg + lock)
        else:
            out[f"{name}.svg"] = svg((-4, -ASCENDER - 4, total + 8, h + 8), lock)
    return out


# ---- Slint -----------------------------------------------------------------

def slint():
    ls, end = letters()
    stone, light = glyph_paths()
    k, gx, gy, wx = lock_geometry()
    rows = ",\n".join(f'        {{ x: {f(x)}, w: {f(w)}, d: "{d}" }}' for x, w, d in ls)
    return f'''// Generated by tools/brand.py: edit the parameters there, not this file.
// The Matte glyph and wordmark (docs/brand.md), drawn from their geometry.

import {{ Theme }} from "theme.slint";

// The glyph: a cabochon in `color`, its highlight in `accent`.
// `size` is the side of its square; the stone is centred in it.
export component Glyph {{
    in property <length> size: 48px;
    in property <color> color: Theme.text;
    in property <color> accent: Theme.accent;
    width: root.size;
    height: root.size;
    for part[k] in [
        {{ d: "{stone}" }},
        {{ d: "{light}" }},
    ]: Path {{
        width: 100%;
        height: 100%;
        viewbox-x: 0;
        viewbox-y: 0;
        viewbox-width: 48;
        viewbox-height: 48;
        commands: part.d;
        fill: k == 0 ? root.color : root.accent;
    }}
}}

// The wordmark. `size` is its x-height; the t's rise {f(ASCENDER)}/24 above it.
export component Wordmark {{
    in property <length> size: 24px;
    in property <color> color: Theme.text;
    // The full stop, in the accent.
    in property <bool> dot: true;
    property <length> u: root.size / 24;
    width: (root.dot ? {f(end + DOT)} : {f(end - DOT_GAP)}) * root.u;
    height: {f(24 + ASCENDER)} * root.u;
    for g in [
{rows},
    ]: Path {{
        x: g.x * root.u;
        y: 0;
        width: g.w * root.u;
        height: {f(24 + ASCENDER)} * root.u;
        viewbox-x: 0;
        viewbox-y: -{f(ASCENDER)};
        viewbox-width: g.w;
        viewbox-height: {f(24 + ASCENDER)};
        commands: g.d;
        fill: root.color;
        fill-rule: evenodd;
    }}
    if root.dot: Rectangle {{
        x: {f(end)} * root.u;
        y: {f(24 + ASCENDER - DOT)} * root.u;
        width: {f(DOT)} * root.u;
        height: {f(DOT)} * root.u;
        border-radius: {f(DOT / 4)} * root.u;
        background: Theme.accent;
    }}
}}

// The glyph and the wordmark side by side, the stone centred on the
// x-height. `size` is the wordmark's x-height.
export component Lockup {{
    in property <length> size: 24px;
    in property <color> color: Theme.text;
    in property <color> accent: Theme.accent;
    property <length> u: root.size / 24;
    width: {f(wx + end + DOT)} * root.u;
    height: {f(24 + ASCENDER)} * root.u;
    Glyph {{
        x: {f(gx)} * root.u;
        y: {f(gy)} * root.u;
        size: {f(48 * k)} * root.u;
        color: root.color;
        accent: root.accent;
    }}
    Wordmark {{
        x: {f(wx)} * root.u;
        y: 0;
        size: root.size;
        color: root.color;
    }}
}}
'''


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--png", action="store_true", help="also render PNGs into brand/png/ with ImageMagick")
    args = ap.parse_args()
    out = ROOT / "brand"
    out.mkdir(exist_ok=True)
    for old in out.glob("*.svg"):
        old.unlink()
    for name, text in files().items():
        (out / name).write_text(text)
        print(out / name)
    ui = ROOT / "src/lib/app/ui/brand.slint"
    ui.write_text(slint())
    print(ui)
    if args.png:
        magick = shutil.which("magick") or shutil.which("convert")
        if not magick:
            raise SystemExit("--png needs ImageMagick")
        png = out / "png"
        png.mkdir(exist_ok=True)
        for old in png.glob("*.png"):
            old.unlink()
        for name, size in [("icon", 512), ("glyph", 512), ("banner", 1600), ("banner-dark", 1600)]:
            dst = png / f"{name}.png"
            subprocess.run([magick, "-background", "none", "-density", "1200", str(out / f"{name}.svg"),
                            "-resize", f"{size}x", str(dst)], check=True)
            print(dst)


if __name__ == "__main__":
    main()
