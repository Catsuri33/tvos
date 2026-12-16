# 0068: The TV's game mode while a game streams

**Decision.** While a realtime stream plays (decision 0066), the shell tells
the TV that the picture is a game: HDMI content type Game, in the AVI
InfoFrame, through the connector's `content type` property. When the stream
ends, the content type goes back to No Data. It is asked for only when:

- the TV declares the Game content type in its EDID (the CNC3 bit of the
  HDMI 1.4 vendor-specific block), and the driver has the property (the
  HDMI drivers: i915, amdgpu, the Raspberry Pi's vc4; not virtio-gpu);
- **TV game mode** is on in Settings > Display (it is by default).

A stream that replaces a realtime one (an app seeks) says for itself;
switching the setting while a game plays applies at once. The shell that
starts finds the TV in game mode if the last one stopped during a game, and
takes it out.

**Why.** A TV processes its picture before it shows it: motion smoothing,
noise reduction, sharpening. That often costs 50 ms or more: more than
everything in the box together (decision 0066), and the viewer can't
see where it comes from. Most TVs have a game mode that skips it, and
switch to it on their own when the source says it sends a game. Doing it
only while a game streams keeps films in the picture mode the viewer chose.

**What the box shows.** Settings > Display has the switch, under Video. Its
line says when the TV declares no game mode, so the viewer knows to pick it
on the TV. Settings > Diagnostics lists the content types the TV declares.

**Limits.**

- **ALLM** (HDMI 2.1 Auto Low Latency Mode, in the HDMI Forum block, which
  Diagnostics already shows) is the other way to ask, and the one some TVs
  listen to. Linux has no DRM property for it: the kernel would have to send
  the HDMI Forum vendor-specific InfoFrame. Most TVs that have ALLM also
  follow the content type.
- Some drivers resync the output to change the AVI InfoFrame, and some TVs
  blank while they change picture mode: once at the start of a game and once
  at its end.
- A TV without the Game type in its EDID gets nothing: the HDMI
  specification lets a source send a content type only when the TV declares
  it.
- The display mode is not changed for a game: it plays at the menus' mode,
  as every app stream does. Variable refresh rate is not turned on either;
  the PC sends a picture when it has drawn one, so it is worth trying when a
  game stream can be measured (`examples/realtime-stream-sandboxed`).

**Not chosen.** A setting per app, or an API for the app to ask: the stream
already says it is realtime, and only a game or a desktop is. Leaving the
TV in game mode while the streaming app is on screen: its menus are not
worth the TV's picture mode change, and the viewer may watch a film after.
