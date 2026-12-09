# Matte

The system's name, its logo and how they're used. The files are in
[`brand/`](../brand/), drawn by [`tools/brand.py`](../tools/brand.py)
(rerun it after changing a shape); the reasons for the rename are in
[decision 0047](decisions/0047-matte.md).

<p align="center"><img src="../brand/banner-dark.svg" width="560" alt="The Matte wordmark, Chalk on Graphite, with its Clay full stop"></p>

## The idea

A matte finish is one that doesn't shine back at you. That is the whole
brief: a thing in the room that stays quiet until it's asked for, then does
exactly what it was asked, and nothing more. No gloss, no gradients, no
sparkle, no exclamation marks. Matte is confident because it is plain.

The name is short, says itself the same in English and French, and isn't
about television: the brand can outlive any one screen.

## The mark

<img src="../brand/icon.svg" width="96" align="right" alt="The Matte icon: a Chalk m on a Clay tile">

The mark is an **m cut from a block**: a solid slab with two arched windows
opening at its foot. It reads as a letter, as a pair of doorways, and as a
picture mat, the card with a window that frames a print. It is never drawn
as an outline, never shaded, never rotated.

- `mark.svg`, `mark-chalk.svg`, `mark-clay.svg`: the m alone, in Graphite,
  Chalk or Clay, with a quarter of its width as clear space on every side.
- `icon.svg`: the app and favicon form, the Chalk m on a Clay tile.
- In Slint: `Icons.matte` (24×24, draw it `filled`).

## The wordmark

`matte`, always lowercase, always followed by **Clay's full stop**: a small
square dot, the one warm thing on a quiet surface. The letters aren't set
in a font. They are built from the mark, on one grid:

| | |
| --- | --- |
| x-height | 24 units; the t's rise 8 above it |
| stems and bands | 4 units upright, 4 to 6 across |
| outer corners | rounded at 7 units |
| inner corners | rounded at 2 to 3 units |
| terminals | cut square, never rounded |
| the t t | one crossbar for both: the wordmark's signature |

- `wordmark.svg`, `wordmark-chalk.svg`: without the dot, for small sizes
  and running text.
- `banner.svg`, `banner-dark.svg`: with the dot, on its ground.
- In Slint: `Wordmark` from `@tvos/components.slint` (`size` is its x-height;
  `dot: false` drops the full stop). It is on the boot splash and in Home's
  top bar.

Below 14 px of x-height, use the mark instead.

## Colour

Two grounds and one accent. Everything else is a step between the grounds.

| | Hex | Used for |
| --- | --- | --- |
| **Graphite** | `#0E0D0C` | The screen's ground (`Theme.ground`), ink on paper |
| **Chalk** | `#F2EEE7` | Text on Graphite (`Theme.text`), paper |
| **Clay** | `#E07A4F` | The accent (`Theme.accent`): the full stop, progress, what's on |
| Stone | `#968F85` | Quiet text (`Theme.text-3`) |

Both grounds are warm, a touch away from pure black and white, the way
unglazed clay and plaster are. Clay is used sparingly, in small pieces:
never as a large fill, never for text longer than a word. Focus stays
pure white (`Theme.focus`): the one thing on screen brighter than Chalk,
so it is always where the eye lands.

Clay on Graphite contrasts at 6.5:1, Chalk on Graphite at 16.8:1, Stone at 6:1.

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
- Don't recolour the full stop, or use it without the wordmark.
- Don't set the mark on a busy picture without a Graphite or Chalk tile.
- Don't use Clay for large areas, or as a background behind text.
