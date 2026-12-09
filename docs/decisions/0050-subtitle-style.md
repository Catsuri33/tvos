# 0050: The viewer chooses how subtitles look

**Decision.** Settings > Accessibility has a Subtitles section: Size
(Small, Default, Large, Extra large), Text colour (White, Yellow, Cyan,
Green) and Background (Outline, Drop shadow, Semi-transparent box, Black
box). Default, White and Outline are the look subtitles always had. The
player reads them when a title opens: a change shows from the next title.

**Why.** Subtitles have to be read from three metres, over any picture: a
bright sky under white letters, a viewer who sees less well. Apple TV and
Android TV have the same three settings, in Accessibility.

**What changes.**
- *Plain text* (SRT, WebVTT, MP4's, a file next to the video, what an app
  adds): all three. libass draws them with its selective style override:
  colours and border only, so where and how the text sits stays the
  file's.
- *Authored ASS/SSA* (karaoke, signs, styled anime subtitles): only the
  size. Their colours and boxes are the author's, and overriding them
  breaks what they place. The size is libass's font scale, which takes
  every event.
- *Picture subtitles* (DVD, Blu-ray PGS, DVB) can't change: they are
  pictures. The page says so.

**How it looks.** libass's style values are in a 288-line script's units,
those of FFmpeg's plain text headers: Outline is a 1.5 black border; Drop
shadow a 2-unit half-transparent black shadow and no border; the boxes are
libass's BorderStyle 4 (libass 0.17: one box behind the whole subtitle,
in the back colour, 3 units around the text), black at 0x60 transparency
or opaque. Not BorderStyle 3: it draws a box per line, and on two lines
they overlap, a darker band between them. Sizes are 0.75, 1, 1.3 and 1.6
of what the subtitle gives.

**The sample.** Above Size, a line over a light picture shows the choice.
Settings draws it with Slint, at the size the player draws plain text (a
16-unit font in a 288-line script, at the screen's height): close, not
libass's exact pixels.

**Not yet.** A change shown on the title playing (the player would be told
and libass would render again); the font, and the subtitles' position.
