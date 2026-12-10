# Matte

The system's name, its logo and how they're used. The files are in
[`brand/`](../brand/), drawn by [`tools/brand.py`](../tools/brand.py)
(rerun it after changing a shape); the reasons for the rename are in
[decision 0047](decisions/0047-matte.md).

<p align="center"><img src="../brand/banner-dark.svg" width="560" alt="The Matte glyph and wordmark, Chalk on Graphite, the back panel and the full stop in Sky"></p>

## The idea

A matte finish is one that doesn't shine back at you. That is the whole
brief: a thing in the room that stays quiet until it's asked for, then does
exactly what it was asked, and nothing more. No gloss, no gradients, no
sparkle, no exclamation marks. Matte is confident because it is plain.

The name is short, says itself the same in English and French, and isn't
about television: the brand can outlive any one screen.

## The glyph

<img src="../brand/icon.svg" width="96" align="right" alt="The Matte icon: three slanted panels, Sky to Chalk, on a Graphite tile">

The glyph is **the cascade**: three panels, slanted like screens seen from
the couch, one in front of the other. The one at the back is in the
accent, the one in front in the ink and the middle one halfway between, so
the colour comes forward to you. It is the brand on its own, where there
is no room for the word: the app icon, the favicon, the remote's button, a
sticker on the box.

- Drawn by `tools/brand.py` on a 48-unit square: three rounded panels,
  smaller from back to front, sheared upward by 0.42, centred, with a
  0.9-unit groove around each front panel.
- The back panel is in the accent (Sky on Graphite, Cobalt on Chalk), the
  front one in the ink (Chalk or Graphite), the middle one their even
  mix. In one colour, all three are in the ink and only the grooves
  separate them.
- `glyph.svg` (on dark), `glyph-light.svg` (on light), `glyph-mono.svg`
  and `glyph-mono-chalk.svg` (one colour, for print, engraving, fax). The
  grooves are cut out, so the files sit on any ground.
- `icon.svg`: the app and favicon form, the glyph on a Graphite tile.
- Clear space: a sixth of its size on every side.
- Beside the wordmark, the glyph is 33 units tall, centred a little above
  the x-height's middle, 10 units before the m.
- In Slint, from `@matte/components.slint`: `Glyph` (`size`, `color`,
  `accent`, `ground`) and `Lockup` (the glyph and the wordmark, `size`
  being the x-height). `ground` is the colour behind them: the grooves are
  drawn in it.

Never draw it as an outline, never reorder the colours (the accent stays
at the back), never add a shadow or a fourth panel.

## The wordmark

`matte`, always lowercase, always followed by its **full stop in the
accent**: a small square dot, the one bright thing on a quiet surface. The
letters aren't set in a font. They are built on one grid:

| | |
| --- | --- |
| x-height | 24 units; the t's rise 9 above it, cut on a slant |
| stems | 5.25 units: every upright |
| horizontals | 4.5 units: optically thinner than the stems, so the word stands on its legs |
| outer corners | rounded at 6.5 units |
| inner corners | rounded at 2.25 units |
| terminals | cut square, never rounded |
| spacing | by eye, not by number: m‑a 3.6, a‑t 2.6, t‑e 3.2 |
| the a | a bowl and a stem: the stem's corners are square and a 2-unit slit at the baseline parts it from the bowl, so the a never reads as an o |
| the t t | one crossbar for both: the wordmark's signature |
| the full stop | one stem square, 2.6 after the e |

- `wordmark.svg`, `wordmark-chalk.svg`: with the full stop.
  `wordmark-plain.svg`: without it, for running text.
- `lockup.svg`, `lockup-chalk.svg`: the glyph, as tall as the word from
  ascender to baseline, then the word. `banner.svg`, `banner-dark.svg`:
  the same on its ground.
- In Slint: `Wordmark` from `@matte/components.slint` (`size` is its
  x-height; `dot: false` drops the full stop). The boot splash shows the
  lockup, Home's top bar a small one.

Below 14 px of x-height, use the glyph instead.

All of it is drawn by `tools/brand.py` from the parameters at its top; it
also writes `src/lib/app/ui/brand.slint`. Change a number there, rerun it,
and the files and the UI follow.

## Colour

Two grounds and one accent. Everything else is a step between the grounds.

| | Hex | Used for |
| --- | --- | --- |
| **Graphite** | `#0E0D0C` | The screen's ground (`Theme.ground`), ink on paper |
| **Chalk** | `#F2EEE7` | Text on Graphite (`Theme.text`), paper |
| **Sky** | `#7AB8FF` | The accent on Graphite (`Theme.accent`): the glyph's back panel, the full stop, progress, what's on |
| Cobalt | `#1F5FAF` | Sky's stand-in on Chalk, where Sky wouldn't show |
| Stone | `#968F85` | Quiet text (`Theme.text-3`) |

Both grounds are warm, a touch away from pure black and white, the way
unglazed clay and plaster are. Against them, Sky (the blue the interface has always had) is the one
clear, cool colour: small pieces only, never a large fill. Text set on
Sky is Graphite, never Chalk. Focus stays pure white (`Theme.focus`): the one
thing on screen brighter than Chalk, so it is always where the eye lands.

Sky on Graphite contrasts at 9.4:1, Cobalt on Chalk at 5.5:1, Chalk on
Graphite at 16.8:1, Stone on Graphite at 6:1.

## Type

The wordmark is drawn; everything else is set in the two families the
system already ships, both under the SIL Open Font License:

- **Space Grotesk** (`Theme.display-font`): titles and big numbers.
- **Inter** (`Theme.ui-font`): everything else.

## Voice

Matte talks the way it looks:

- Short, plain sentences. Say what happened and what to do next.
- Name the thing, not the technology: "This drive is formatted as NTFS,
  which Matte doesn't read", not "Unsupported filesystem".
- No exclamation marks, no "Oops", no "Awesome".
- "Matte" is the system's name in sentences, capitalised; `matte` in
  lowercase is only ever the wordmark.

## Don't

- Don't put the wordmark in a font, stretch it, outline it or add effects.
- Don't recolour the full stop or the back panel with anything but Sky or Cobalt.
- Don't set the glyph on a busy picture without a Graphite or Chalk tile.
- Don't use Sky for large areas, or put Chalk text on it.
- Don't put Sky on Chalk: use Cobalt.
