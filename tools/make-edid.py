#!/usr/bin/env python3
"""Write the EDID of the simulated TV used by the QEMU board.

QEMU's own EDID describes a 60 Hz monitor. A TV offers more, and Matte
decisions depend on it, so the QEMU kernel gets this EDID instead
(drm.edid_firmware=, built into the kernel):

  - 1080p at 120, 100, 60, 50, 30, 25 and 24 Hz and 720p at 60 and 50 Hz
    (CTA VICs 63, 64, 16, 31, 34, 33, 32, 4, 19; the kernel adds the
    119.88 / 59.94 / 29.97 / 23.976 variants itself), plus the 640x480 every
    EDID has: Settings lists every resolution and rate the TV offers,
    above 60 Hz too,
  - HDR static metadata: SDR, HDR10 (PQ) and HLG, plus HDR10+,
  - 10 and 12-bit deep colour (RGB and YCbCr 4:4:4), YCbCr 4:4:4 and
    4:2:2, BT.2020 and DCI-P3 colorimetry, ALLM, the Graphics and Game
    content types (the TV's game mode when a game streams),
  - sound like a TV's: stereo LPCM, AC-3 5.1 and E-AC-3 with Atmos, with
    its speakers (front left/right, centre, LFE),
  - HDMI 2.1 VRR from 48 Hz up to the mode's refresh (HDMI Forum VSDB,
    VRRmax 0; virtio-gpu can't use it, which is the point: the box must
    notice and say so),
  - name "Matte Test TV", manufacturer "TVS".

usage: tools/make-edid.py <out.bin>
"""
import sys

if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)

import sys


def dtd(clock_khz, ha, hb, hso, hsw, va, vb, vso, vsw, w_mm, h_mm):
    c = clock_khz // 10
    return bytes([
        c & 0xFF, c >> 8,
        ha & 0xFF, hb & 0xFF, ((ha >> 8) << 4) | (hb >> 8),
        va & 0xFF, vb & 0xFF, ((va >> 8) << 4) | (vb >> 8),
        hso & 0xFF, hsw & 0xFF, ((vso & 0xF) << 4) | (vsw & 0xF),
        ((hso >> 8) << 6) | ((hsw >> 8) << 4) | ((vso >> 4) << 2) | (vsw >> 4),
        w_mm & 0xFF, h_mm & 0xFF, ((w_mm >> 8) << 4) | (h_mm >> 8),
        0, 0, 0x1E,  # no border; digital separate sync, +h +v
    ])


def text_descriptor(tag, text):
    raw = text.encode()[:13]
    if len(raw) < 13:
        raw += b"\n" + b" " * (12 - len(raw))
    return bytes([0, 0, 0, tag, 0]) + raw


def checksum(block):
    return bytes(block) + bytes([(-sum(block)) & 0xFF])


def base_block():
    b = bytearray(b"\x00\xff\xff\xff\xff\xff\xff\x00")
    m = lambda ch: ord(ch) - 64
    b += (m("T") << 10 | m("V") << 5 | m("S")).to_bytes(2, "big")
    b += (1).to_bytes(2, "little") + (0).to_bytes(4, "little")
    b += bytes([1, 2026 - 1990, 1, 3])        # week, year, EDID 1.3 (what HDMI requires)
    b += bytes([0x80, 110, 62, 0x78, 0x0E])   # digital, 110x62 cm, gamma 2.2, RGB colour, sRGB
    b += bytes([0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54])  # sRGB primaries
    b += bytes([0x20, 0, 0]) + b"\x01\x01" * 8  # 640x480p60 (required), no standard timings
    b += dtd(148500, 1920, 280, 88, 44, 1080, 45, 4, 5, 1100, 620)  # 1080p60, preferred
    b += text_descriptor(0xFC, "Matte Test TV")
    b += bytes([0, 0, 0, 0xFD, 0, 23, 121, 15, 140, 30, 0x00, 0x0A]) + b" " * 6  # range limits: 23-121 Hz, 15-140 kHz, 300 MHz
    b += bytes([0, 0, 0, 0x10, 0]) + bytes(13)  # dummy
    b += bytes([1])                             # one extension
    assert len(b) == 127
    return checksum(b)


def cta_block():
    vics = [16, 31, 34, 33, 32, 63, 64, 4, 19]  # 1080p60, 50, 30, 25, 24, 120, 100; 720p60, 50 (native: the DTD)
    video = bytes([(2 << 5) | len(vics)] + vics)
    # Extended tag 0x06: HDR static metadata. EOTFs: SDR (bit 0), PQ (bit 2),
    # HLG (bit 3); static metadata type 1; max / max frame-average / min luminance.
    hdr_payload = [0x06, 0x0D, 0x01, 0x78, 0x5A, 0x00]
    hdr = bytes([(7 << 5) | len(hdr_payload)] + hdr_payload)
    vcdb = bytes([(7 << 5) | 2, 0x00, 0x4A])   # video capability: selectable RGB quantization, underscanned
    # Short audio descriptors: LPCM 2 ch 32/44.1/48 kHz 16/20/24-bit; AC-3
    # 6 ch 32-48 kHz up to 640 kbit/s; E-AC-3 8 ch 44.1/48 kHz with JOC (Atmos).
    sads = [(1 << 3) | 1, 0x07, 0x07, (2 << 3) | 5, 0x07, 80, (10 << 3) | 7, 0x06, 0x01]
    audio = bytes([(1 << 5) | len(sads)] + sads)
    speakers = bytes([(4 << 5) | 3, 0x07, 0x00, 0x00])  # FL/FR, LFE, FC
    colorimetry = bytes([(7 << 5) | 3, 0x05, 0xC0, 0x80])  # BT.2020 YCC + RGB; DCI-P3
    hdr10plus = bytes([(7 << 5) | 5, 0x01, 0x8B, 0x84, 0x90, 0x01])  # HDR10+ (OUI 90-84-8B), application version 1
    # HDMI 1.4 VSDB (OUI 00-0C-03, physical address 1.0.0.0, max TMDS 340 MHz),
    # required before the HDMI Forum block.
    # Deep colour 30 and 36 bit, in YCbCr 4:4:4 too. Content types (CNC):
    # Graphics and Game.
    hdmi = bytes([(3 << 5) | 8, 0x03, 0x0C, 0x00, 0x10, 0x00, 0x38, 340 // 5, 0x09])
    # HDMI Forum VSDB: version 1, max TMDS 600 MHz, SCDC; ALLM; VRRmin 48, VRRmax 0.
    hf_payload = [0xD8, 0x5D, 0xC4, 1, 600 // 5, 0x80, 0, 0x02, 48, 0]
    hf = bytes([(3 << 5) | len(hf_payload)] + hf_payload)
    blocks = video + audio + speakers + vcdb + colorimetry + hdmi + hf + hdr + hdr10plus
    # Underscanned by default, basic audio, YCbCr 4:4:4 and 4:2:2, one native mode.
    b = bytearray([0x02, 0x03, 4 + len(blocks), 0xF1]) + blocks
    b += bytes(127 - len(b))
    return checksum(b)


edid = base_block() + cta_block()
assert len(edid) == 256
with open(sys.argv[1], "wb") as f:
    f.write(edid)
