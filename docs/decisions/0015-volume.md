# 0015: Volume of outputs that get PCM only

**Decision.** When sound is decoded here and nothing passes through to the
output, the volume is ours: the player scales the samples, and the volume
keys and Mute change it. An output that takes
bitstreams (decision 0014) keeps its volume on the receiver or TV, and the
keys go to it over HDMI-CEC, as before.

Which one is decided per output from its settings, not per title: an
output gets PCM only when Surround sound is Decode to PCM or Stereo, every
passthrough format is off for it, or it decodes none (headphones, USB
DACs, Bluetooth, analog, most TVs' HDMI with nothing on). Deciding per
title would make an AAC film quieter than a Dolby Digital one on the same
receiver, and move the volume keys between two places. audiod reports it
(`AudioOutput::volume_percent` is `Some`, `AudioStatus::volume_method` is
`Software`).

**Per device.** The level is saved with the device's other settings
(`volume_percent` in `audio_devices`): the headset keeps its own level, and
the TV's comes back when it is unplugged. A device starts where
`[volume] initial_percent` in `audio-formats.toml` puts its kind: 100 % for
HDMI (the TV has its own volume), 50 % for the rest.

**Scale.** 0 to 100 % in `step_percent` steps (5), even in decibels: 100 %
is 0 dB, 1 % is `range_db` (40 dB) below, 0 % is silence. Every step
sounds the same size, which a linear factor doesn't do.

**Who applies it.** The player, on the PCM it writes to ALSA, after
decoding, resampling and mixing down: S16 or S32, rounded, never on a
passthrough burst. A change ramps across the next chunk, so it never
clicks, and is heard within the device's 200 ms buffer. The shell sends
the level to the player at once (`PlayerCommand::Volume`) and saves it;
the player also follows the settings file (re-read when the shell writes
it) and the output audiod reports, so a new title, another device or another process's
change all land on the right level. The file may be written up to a
second later than the level is sent: a level the shell sent wins over the
file until the file has it too, the output changes, or 5 s pass, so the
volume never jumps back to the level before while the file catches up. Hardware mixers stay where they are:
analog outputs at 0 dB, the rest untouched. 0 dB is read from each
control's dB scale (its TLV data), never a share of its raw range: HD-Audio
amps step in dB, so 70 % of the range was about -20 dB per control, and
Master, Speaker and PCM in series stacked to -40 dB or more under the
software level. Steps above 0 dB are left out so nothing clips; a control
with no dB scale goes to the top of its range.

**Mute** is the level 0, saved like any other; Mute again, or Volume up,
goes back to the level it was muted from.

**Shown.** A volume key shows an indicator at the top of the screen for
2 s, over any screen, Quick settings included. Quick settings has no
volume slider. Nothing is shown while the receiver or TV has the volume.

**Not done.** UI sounds would be scaled the same way once there are any.
16-bit output loses resolution as the level drops (no dither on the
scaling); 24 bits (Settings > Sound > the device > Bit depth) keeps it.
