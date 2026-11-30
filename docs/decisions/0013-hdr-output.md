# 0013: HDR video switches the TV to HDR

**Decision.** With HDR set to Auto, HDR video (HDR10 / PQ, HLG) switches
the TV to that signal for as long as it plays, and the picture is sent as
it is: no tone mapping. Menus stay SDR; leaving the video switches back
at once. The TV must declare the transfer in its EDID, and the GPU driver
must offer `HDR_OUTPUT_METADATA`, `Colorspace` and a `max bpc` of at
least 10 on the output; otherwise, or with HDR Off, the video is
tone-mapped into SDR (decision 0012) and Settings says why Auto can't
work.

**The switch** (`KmsDisplay::set_hdr`, legacy property sets, each one a
commit the kernel may turn into a mode set):

- `max bpc` 10, `Colorspace` BT2020_RGB;
- `HDR_OUTPUT_METADATA`: a static metadata type 1 infoframe (CTA-861-G)
  with the EOTF (ST 2084 or HLG) and the content's mastering display
  (ST 2086) and light levels (MaxCLL, MaxFALL), from the container or,
  when it has none, from the first frame's SEI (the player decodes it at
  open, then rewinds); zeros (unknown) when there are none at all;
- new scanout buffers in XRGB2101010.

Going back restores `max bpc`, `Colorspace` Default, no metadata, and
XRGB8888 buffers.

**The picture.** The shell tells the player the signal with the screen
size (`PlayerCommand::Output { signal }`); the player makes a new frame
ring and sends frames in that transfer as 10-bit BT.2020 RGB (swscale to
RGB48, packed), subtitles converted into the signal. The UI over the
video (controls, toasts, panels) is SDR: it is converted as it is blended,
BT.709 to BT.2020 with SDR white at HDR reference white (BT.2408: 203
nits in PQ, 75% in HLG), as a TV shows SDR in HDR mode.

**Not done.** Dolby Vision (its HDR10 base layer plays, as HDR10) and
HDR10+ dynamic metadata. HLG video on a TV that accepts only HDR10 is
tone-mapped rather than converted to PQ. The whole path is on the CPU;
the plane path (decision 0003) will put frames on a KMS plane instead.
