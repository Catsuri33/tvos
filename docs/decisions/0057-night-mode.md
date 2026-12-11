# 0057: Night mode

**Decision.** Settings > Sound > Night mode, and a Night mode tile in
Quick settings, make loud passages quieter and quiet ones louder. It is
for watching late without waking anyone, or keeping the dialogue audible
without the explosions shaking the room, as Apple TV's Reduce Loud Sounds
does.

**For the box, not a device.** Unlike every other audio setting (decision
0010), it is one switch for the box (`night_mode` in `settings.toml`).
It is a way of listening that changes with the hour, not a property of the
TV or the headset, and it has to be one press away: the Quick settings
tile sits under Audio output, beside the sleep timer (decision 0049). OK
turns it on or off, and the panel stays open with the tile saying which.

**Where.** The player applies it to the PCM it decodes:
- just before the volume (decision 0015), on films and on the sound apps
  hand to the player (decision 0041) alike;
- never on a passthrough burst (decision 0014): the receiver or the TV
  decodes those, and has its own night mode or dynamic range setting.
  Settings > Sound says so when the device in use takes formats as they
  are ("Not for AC-3, E-AC-3, which go to Living room as they are: use its
  own night mode");
- the player follows the setting while it plays: from Quick settings
  over a film, the change is heard within a quarter of a second;
- the information panel says "night mode" after the output format while
  it applies.

**How.** A feed-forward compressor on all channels at once, so the sound
doesn't move between speakers, then a limiter:
- the compressor: threshold -24 dBFS, ratio 3:1, 8 dB soft knee, attack
  5 ms, release 250 ms, and +6 dB of make-up gain, which lifts quiet
  dialogue;
- the limiter keeps every sample under -1 dBFS: down at once, back up
  over 60 ms.

There is no look-ahead: nothing is delayed, so lip sync, the audio delay
setting and pause, which takes back what the device hadn't played, work
as without it. Going back to 16 bits is dithered, as the decoder's own
conversion is. The state starts again at each seek, title or rate. It
costs about 0.3 % of a PC core for 7.1 at 48 kHz (`night_cost`, an
ignored test, measures it on a board).

**Not yet.** Dolby's own compression data, which FFmpeg's AC-3 decoder
can apply, isn't driven by the setting: the compressor works on every
format the same way. Clearer dialogue (the centre channel raised, a
presence boost in stereo) and an even volume across apps and titles
(EBU R128 loudness, ReplayGain) are the next steps, as settings of
their own.
