# 0064: An app picks how its music's screen looks

**Decision.** An app whose music is on picks how the player's screen
looks for it, among layouts the shell draws: `look`, on
`org.matte.nowplaying.v1.Set` and `org.matte.music.v1.Play`. It has a
**layout** and a **tint**. Everything else stays the system's: the
buttons, the keys, the progress bar, the panels (Queue, Lyrics, About),
Home's pill and Quick settings' card.

## Why

Encore (decision 0041) drew its own Now Playing screen, Spotify's way:
the cover at the left, what plays large at its right, a backdrop in the
cover's colour. Decision 0062 moved it to the system's screens, which put
the cover in the middle and what plays small at the bottom, as for any
music. A music service wants its screen to look like it; the viewer wants
the same keys and panels in every app. The app picks, the shell draws.

An app can't draw the screen itself: a sandboxed app has no part in the
shell's window, and its own screen is gone once it is left (decision
0063) while its music still shows.

## The look

- **`layout`**:
  - `centered`, the default: the cover in the middle, what plays at the
    bottom left with the buttons (decision 0061).
  - `side`: the cover at the left, 620 px; at its right, its foot on the
    cover's, "PLAYING FROM …", the title large (two lines at most), the
    badges (E) with the artists, and the app's note. The buttons and the
    progress bar stay where they are, and the title is no longer above
    them. With the lyrics on, the screen is `centered`'s: the lyrics take
    the cover's place.
- **`tint`**, `"#RRGGBB"`: under the backdrop and washed over its top,
  and the colour of what is on (the dots under Shuffle, Repeat, Lyrics
  and the heart, and their icons). Anything else is ignored, and the
  theme's colours stay. Focus stays white: it is the viewer's, the same
  everywhere.
- It is the music's while it plays: `Set` gives it each time (left out:
  the default), `Play` for the whole queue. Other music, another look.

## For apps

- Sandboxed: `look: ?Look` on `Set` and `Play`, `type Look (layout:
  ?(centered, side), tint: ?string)`. No new level: `nowplaying` and
  `music` level 2 have it from the start.
- Native: `look: MusicLook { layout: MusicLayout, tint: Option<[u8; 3]> }`
  in `NowPlayingState` and `MusicRequest`.

## Not now

- More layouts (a full-screen cover, the lyrics beside the cover): when an
  app needs one.
- A font, a logo or the app's own pictures on the screen: a look stays the
  system's, only arranged.
- A tint taken from the cover by the shell: the app knows its cover and
  can say it.
