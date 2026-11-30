/* The player's whole interface to FFmpeg and alsa-lib. See tav.c. */
#pragma once
#include <stdint.h>

typedef struct tav tav;
typedef struct tav_pcm tav_pcm;

enum { TAV_EOF = 0, TAV_VIDEO = 1, TAV_AUDIO = 2 };

struct tav_info {
    int64_t duration_us; /* 0 if unknown (live, generated) */
    int width, height;   /* 0 without video */
    int fps_num, fps_den;
    int transfer; /* 0 SDR, 1 PQ (HDR10), 2 HLG */
    int hw;       /* video decoded by the GPU (VA-API) */
    int audio_channels, audio_rate;
    char video_codec[32], audio_codec[32], audio_lang[16], title[256];
    /* Details for the player's information panel. */
    char container[64];      /* "Matroska / WebM" */
    char video_profile[32];  /* "Main 10" */
    char pixel_format[32];   /* as coded: "yuv420p10le" */
    int bit_depth;
    char primaries[24], transfer_name[24], range[8];
    int64_t video_bitrate, audio_bitrate, bitrate; /* bit/s, 0 if unknown */
    char audio_profile[32];  /* "DTS-HD MA" */
    char audio_layout[64];   /* "5.1(side)" */
    char audio_sample_format[16];
    int audio_tracks, subtitle_tracks;
    int decode_threads;      /* software decoding threads */
    char hw_driver[160];     /* VA-API driver vendor string, if on the GPU */
    char frame_format[32];   /* what the decoder hands out: "vaapi", "yuv420p" */
    char frame_sw_format[32];/* frames copied from the GPU are in this format */
    int64_t frames_decoded, gpu_frames;
};

/* `lavfi`: `url` is an FFmpeg filter graph (generated streams). */
tav *tav_open(const char *url, int lavfi, int hwaccel, char *err, int errlen);
void tav_close(tav *t);
void tav_info(tav *t, struct tav_info *info);
/* Video frames are scaled to fit w x h (BGRX), with black bars. */
int tav_set_video_output(tav *t, int w, int h);
/* Audio as interleaved S16 at `rate`, 2, 6 or 8 channels in ALSA order.
 * Returns the channel count used. */
int tav_set_audio_output(tav *t, int rate, int channels);
/* Decode until the next frame: TAV_VIDEO, TAV_AUDIO (pts in *pts_us), TAV_EOF, <0 error. */
int tav_next(tav *t, int64_t *pts_us);
/* The last video frame, converted into dst (out_w x out_h, `stride` bytes per row). */
int tav_video(tav *t, uint8_t *dst, int stride);
/* The last audio frame, converted; returns frames (valid until the next call). */
int tav_audio(tav *t, const int16_t **data);
int tav_seek(tav *t, int64_t us);

tav_pcm *tav_pcm_open(const char *dev, int rate, int channels, char *err, int errlen);
int tav_pcm_write(tav_pcm *p, const int16_t *data, int frames);
int64_t tav_pcm_delay_us(tav_pcm *p);
void tav_pcm_drop(tav_pcm *p);
void tav_pcm_drain(tav_pcm *p);
void tav_pcm_close(tav_pcm *p);
void tav_strerror(int e, char *buf, int len);
