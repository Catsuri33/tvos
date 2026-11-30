# 0012: HDR video on an SDR screen is tone-mapped on the CPU

**Decision.** HDR video (PQ / HDR10, HLG) shown while the TV isn't in HDR
is tone-mapped into SDR by the player, in `src/lib/av/csrc/tonemap.c`,
with a curve the user picks: Settings > Display > Tone mapping. The TV
isn't switched to HDR in this build (no HDR output yet), so for now this
is how all HDR video is shown.

**The curves.** Each maps the content's brightness, up to its peak, onto
the SDR screen, whose 100% stands for diffuse white (203 nits, ITU-R
BT.2408):

- **Natural** (default): ITU-R BT.2390's EETF, in PQ space. Exact up to a
  knee, then a smooth roll-off reaching white at the content's peak.
- **Bright**: Natural on the picture brightened by half, for a bright
  room; highlights are compressed more.
- **Filmic**: John Hable's filmic curve, a toe and a shoulder: deeper
  shadows, soft highlights.
- **Reference**: exact up to diffuse white, anything brighter clipped.

The content's peak is its MaxCLL, else its mastering display's peak
(frame side data, else the container's), else 1000 nits; HLG is always
1000 nits (its reference display) with its system gamma (OOTF) applied.

**How.** swscale scales and converts each HDR frame to RGB48, still in
the source's transfer. Per pixel: each channel to linear light, the curve
on the brightest channel (one gain for all three, so hues hold while
highlights are compressed), BT.2020 to BT.709 primaries, then encoded for
a gamma 2.4 (BT.1886) screen. Tables (rebuilt only when the curve, the
transfer or the peak changes) do the transfers and the curve; rows are
split across every core. A 1080p frame takes about 18 ms on one desktop
core, 4 ms across cores.

The player reads the setting at open and every second while playing; a
change applies from the next frame. The information panel shows the curve,
the transfer and the peak in use.

**Not done.** HDR output (HDR_OUTPUT_METADATA, the TV in HDR10 or HLG):
with it, tone mapping becomes what HDR Off means and Auto sends HDR as is.
Dolby Vision's dynamic metadata is ignored (its HDR10 base layer is what
plays). Tone mapping on the GPU (libplacebo) comes with the plane path.
