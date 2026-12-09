# Matte

The system's name, its logo and how they're used. The files are in
[`brand/`](../brand/), drawn by [`tools/brand.py`](../tools/brand.py)
(rerun it after changing a shape); the reasons for the rename are in
[decision 0047](decisions/0047-matte.md).

<p align="center"><img src="../brand/banner-dark.svg" width="560" alt="The Matte glyph and wordmark, Chalk on Graphite, the inner arch and the full stop in Lichen"></p>

## The idea

A matte finish is one that doesn't shine back at you. That is the whole
brief: a thing in the room that stays quiet until it's asked for, then does
exactly what it was asked, and nothing more. No gloss, no gradients, no
sparkle, no exclamation marks. Matte is confident because it is plain.

The name is short, says itself the same in English and French, and isn't
about television: the brand can outlive any one screen.

## The glyph

<img src="../brand/icon.svg" width="96" align="right" alt="The Matte icon: the two arches on a Graphite tile">

The glyph is **two arches, one inside the other**: the arch of the m,
taken out of the word and doubled. It reads as a doorway, a rainbow seen
at night, a screen's glow on a wall. It is the brand on its own, where
there is no room for the word: the app icon, the favicon, the remote's
button, a sticker on the box.

- Both arches share one centre; each is 6 units thick on a 48-unit square,
  3 apart. The outer arch is in the ink (Chalk or Graphite), the inner one
  in the accent (Lichen on Graphite, Moss on Chalk).
- `glyph.svg` (on dark), `glyph-light.svg` (on light), `glyph-mono.svg`
  and `glyph-mono-chalk.svg` (one colour, for print, engraving, fax).
- `icon.svg`: the app and favicon form, the glyph on a Graphite tile.
- Clear space: a sixth of its size on every side.
- In Slint: `Glyph` from `@tvos/components.slint` (`size`, `color`, `accent`).

Never draw it as an outline, never fill both arches with the accent, never
rotate it: it stands on its feet.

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
| the t t | one crossbar for both: the wordmark's signature |
| the full stop | one stem square, 2.6 after the e |

- `wordmark.svg`, `wordmark-chalk.svg`: with the full stop.
  `wordmark-plain.svg`: without it, for running text.
- `lockup.svg`, `lockup-chalk.svg`: the glyph, as tall as the word from
  ascender to baseline, then the word. `banner.svg`, `banner-dark.svg`:
  the same on its ground.
- In Slint: `Wordmark` from `@tvos/components.slint` (`size` is its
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
| **Lichen** | `#C9F24A` | The accent on Graphite (`Theme.accent`): the inner arch, the full stop, progress, what's on |
| Moss | `#4F6B00` | Lichen's stand-in on Chalk, where Lichen wouldn't show |
| Stone | `#968F85` | Quiet text (`Theme.text-3`) |

Both grounds are warm, a touch away from pure black and white, the way
unglazed clay and plaster are. Against them, Lichen is the one sharp,
living colour: small pieces only, never a large fill. Text set on Lichen
is Graphite, never Chalk. Focus stays pure white (`Theme.focus`): the one
thing on screen brighter than Chalk, so it is always where the eye lands.

Lichen on Graphite contrasts at 15:1, Moss on Chalk at 5.3:1, Chalk on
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
- Don't recolour the full stop or the inner arch with anything but Lichen or Moss.
- Don't set the glyph on a busy picture without a Graphite or Chalk tile.
- Don't use Lichen for large areas, or put Chalk text on it.
- Don't put Lichen on Chalk: use Moss.
