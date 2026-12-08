# 0026: The player's controls

**Decision.** The player's controls follow the layout of the design
mockups (`atv-player*.jpg`, December 2026) in TV OS's own look:

- **Bottom left**: badges (picture size 4K/HD/SD, HDR10 or HLG, the sound
  of the audio track in use: Dolby Atmos, DTS:X, 5.1, 7.1), then the title
  and its subtitle.
- **Bottom right, on the title's line**: round buttons, in this order:
  About (i), Subtitles, Audio, Chapters, Info (•••). Focused, a button is
  white (as every button on TV OS).
- **Under them**: the progress bar across the screen, cut into chapters
  (6 px apart), the playhead a white line; the time played under the
  playhead (with a pause sign when paused), "Ends at 16:15" and the time
  left on the right. A stream (no length) shows neither.
- **Panels** open just above the buttons, over the video, on dark glass
  with their name at the top:
  - Audio and Subtitles: one row per track ("English" then "DTS · 5.1 ·
    its title"), the one in use checked. Subtitles starts with Off.
  - Chapters: one row per chapter with its start time, the one playing
    checked. Picking one seeks there and closes the panel.
  - Info: the playback information panel as it was (video, display, sound,
    playback), in two columns, scrolled with Up and Down.
  - About: poster, name, year · length · ★ score · age rating · genres,
    the story, who made it.

**About and Chapters are optional.** They come from the app that plays
(`PlayRequest::about`, `PlayRequest::chapters`), never guessed by the
shell. Without them their buttons aren't there and the bar is one piece.
Files gives neither; Jellyfin gives both (its server's genres, people,
chapters and poster, fetched when the title is chosen; if that fails it
plays without them). Chapters stored in the file itself aren't read: an
app can add them later.

**Keys.** Three places:

| Focus | Up / Down | Left / Right | OK | Back |
|---|---|---|---|---|
| Progress bar | Up: buttons (the first) · Down: controls up | move the playhead −10 s / +30 s, seek 1 s later (decision 0030) | play / pause; seek now while moving | hide the controls, stop once they are hidden; stay where it plays while moving |
| Buttons | Down: progress bar | next button | open its panel | hide the controls |
| Panel | choose a row / scroll | the next button's panel | pick (lists) | close (back to its button) |

Play, Pause and Play/Pause work everywhere. Menu goes to the buttons (it
used to open the audio and subtitle list); the remote's Info key opens
Info and its Subtitle key opens Subtitles, from anywhere, and close them
again. The controls stay up while a button or panel has the focus.

Back closes what is open before it leaves: a panel, then the controls, then
the title. Paused too: the picture stays alone on the screen until a key
brings the controls up again. While a title opens, Back leaves at once. Stop
always stops.

**Why.** One list per kind of track is shorter to read than the former
"Audio & subtitles" list, chapters need a place, and a panel next to its
button keeps the video in view (the former panels took a third of the
screen).

**Music** (decision 0042) uses the same screen, with its own buttons.
