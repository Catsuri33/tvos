# 0002: The shell owns the display

**Decision.** `matte-shell` is the KMS master. It sets modes, owns the
planes and decides HDR signalling. The player hands over decoded frames
with their presentation times and the shell decides which refresh shows
each one.

**Why.** One process deciding when the screen changes mode means one place
for the policy: keep the firmware mode at boot, switch refresh rate for
content, linger between episodes, never switch twice. The alternative,
handing the display to the player during playback, makes overlays and
transitions the player's problem and splits mode policy across processes.

**Consequences.** Frame timing is shared: the player decodes ahead and
owns the clock, the shell chooses which vblank shows which frame.
`Opened` carries the exact frame rate and the shell picks the mode with
`matte_display::modes` (decision 0004). Today frames reach the shell
through a memory-mapped ring of BGRX frames at the screen's size, copied
by the CPU and drawn under the UI (decision 0003). The intended next step
keeps this split: the player exports VA-API surfaces as dmabufs and the
shell puts them on a KMS overlay plane, with no copy.
