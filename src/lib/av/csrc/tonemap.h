/* Tone mapping: HDR video (PQ or HLG, BT.2020) shown on an SDR screen.
 * See tonemap.c. */
#pragma once
#include <stdint.h>

/* The curves, as tvos_settings::ToneMapping. */
enum { TONE_NATURAL = 0, TONE_BRIGHT = 1, TONE_FILMIC = 2, TONE_REFERENCE = 3 };
/* Source transfers, as tav_info.transfer. */
enum { TONE_PQ = 1, TONE_HLG = 2 };

/* SDR diffuse white in HDR nits (ITU-R BT.2408): what SDR's 100% is. */
#define TONE_SDR_WHITE 203.0

struct tone_map;
struct tone_map *tone_new(void);
void tone_free(struct tone_map *m);

/* Make the tables for a curve, a source transfer, the content's peak
 * brightness (nits; HLG is always 1000) and its primaries. Does nothing
 * when they are the ones it has. */
void tone_setup(struct tone_map *m, int profile, int transfer, double peak_nits, int bt2020);

/* RGB48 (full range, still in the source's transfer and primaries; `src_stride`
 * in samples) into BGRX (`dst_stride` in bytes), w x h, rows split over
 * every core. */
void tone_apply(const struct tone_map *m, const uint16_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h);

/* RGB48 (as for tone_apply) packed as XRGB2101010, unchanged: for a screen
 * in the source's own HDR signal. */
void tone_pack10(const uint16_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h);

/* An SDR colour (8-bit BT.709, gamma 2.4) in an HDR signal (BT.2408):
 * BT.2020, SDR white at 203 nits (PQ) or 75% (HLG), as 10-bit codes. */
void tone_sdr_in_hdr(int transfer, uint8_t r, uint8_t g, uint8_t b, uint16_t out[3]);

/* A curve on its own: brightness `nits` of content peaking at `peak`
 * nits, as a share of the SDR screen's white (0..1, linear light). */
double tone_curve(int profile, double nits, double peak);
