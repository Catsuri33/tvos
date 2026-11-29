# 0002: The shell owns the display

**Decision.** `tvos-shell` is the KMS master. It sets modes, owns the
planes and decides HDR signalling. The player hands over decoded frames
(dmabuf file descriptors over a Unix socket, with presentation times) and
the shell puts them on the video plane.

**Why.** One process deciding when the screen changes mode means one place
for the policy: keep the firmware mode at boot, switch refresh rate for
content, linger between episodes, never switch twice. The alternative,
handing the display to the player during playback, makes overlays and
transitions the player's problem and splits mode policy across processes.

**Consequences.** The player must be able to export frames as dmabufs
(VA-API surfaces can). Frame timing is shared: the player chooses which
frame, the shell chooses which vblank. Today the player is simulated, so
only the mode-switch half of this exists: `Opened` carries the exact frame
rate, the shell picks the mode with `tvos_display::modes`.
