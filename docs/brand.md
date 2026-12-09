# Matte

The system's name, its logo and how they're used. The files are in
[`brand/`](../brand/), drawn by [`tools/brand.py`](../tools/brand.py)
(rerun it after changing a shape); the reasons for the rename are in
[decision 0047](decisions/0047-matte.md).

<p align="center"><img src="../brand/banner-dark.svg" width="560" alt="The Matte glyph and wordmark, Chalk on Graphite, the highlight and the full stop in Sky"></p>

## The idea

A matte finish is one that doesn't shine back at you. That is the whole
brief: a thing in the room that stays quiet until it's asked for, then does
exactly what it was asked, and nothing more. No gloss, no gradients, no
sparkle, no exclamation marks. Matte is confident because it is plain.

The name is short, says itself the same in English and French, and isn't
about television: the brand can outlive any one screen.

## The glyph

<img src="../brand/icon.svg" width="96" align="right" alt="The Matte icon: the cabochon on a Graphite tile">

The glyph is **a cabochon**: a stone polished smooth instead of cut into
facets, and the one highlight the light leaves on it. A cut stone throws
light back from every face; a cabochon has a single soft glint, which is
the brand's idea in one object. It is the brand on its own, where there is
no room for the word: the app icon, the favicon, the remote's button, a
sticker on the box.

- On a 48-unit square: the stone is a pill 38 by 30, centred. The
  highlight is a band 4.2 thick with round ends, along an ellipse 11.5 by
  8.5 centred on the stone, from 196° to 262° (top left, where the light
  comes from).
- The stone is in the ink (Chalk or Graphite), the highlight in the accent
  (Sky on Graphite, Cobalt on Chalk). In one colour, the highlight is cut
  out of the stone.
- `glyph.svg` (on dark), `glyph-light.svg` (on light), `glyph-mono.svg`
  and `glyph-mono-chalk.svg` (one colour, for print, engraving, fax).
- `icon.svg`: the app and favicon form, the glyph on a Graphite tile.
- Clear space: a sixth of its size on every side.
- Beside the wordmark, the stone is 28 units tall (the x-height and a
  little more), centred on the x-height, 9 units before the m.
- In Slint, from `@tvos/components.slint`: `Glyph` (`size`, `color`,
  `accent`) and `Lockup` (the glyph and the wordmark, `size` being the
  x-height).

Never draw it as an outline, never add facets, a second highlight or a
shadow, never move the highlight off the top left.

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
| **Sky** | `#7AB8FF` | The accent on Graphite (`Theme.accent`): the highlight, the full stop, progress, what's on |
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
- Don't recolour the full stop or the highlight with anything but Sky or Cobalt.
- Don't set the glyph on a busy picture without a Graphite or Chalk tile.
- Don't use Sky for large areas, or put Chalk text on it.
- Don't put Sky on Chalk: use Cobalt.
