/*
 * tav: the narrow C layer between tvos-player and FFmpeg / alsa-lib.
 *
 * Rust only sees the functions in tav.h: plain integers, pointers and
 * buffers, no FFmpeg struct layouts. That keeps the player independent of
 * FFmpeg's ABI (the image has 6.1, desktops have newer) and of bindgen.
 *
 * What lives here is mechanics only: demux, decode (VA-API when the GPU
 * has it, software otherwise), scale to the screen, convert audio, ALSA
 * writes. Every decision (which stream, which device, when a frame is
 * shown, A/V sync) is made in Rust.
 */
#include "tav.h"

#include <alsa/asoundlib.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <dlfcn.h>
#include <libavutil/pixdesc.h>
#include <stdio.h>
#include <string.h>

struct tav {
    AVFormatContext *fmt;
    int vi, ai; /* stream indexes, -1 if none */
    AVCodecContext *vdec, *adec;
    AVBufferRef *hw;
    int hw_active;
    AVPacket *pkt;
    AVFrame *frame, *sw;
    int eof_sent;
    /* video output */
    struct SwsContext *sws;
    /* What `sws` was made for: source size, format, colours; output size. */
    int sws_key[7];
    int out_w, out_h;
    /* Last decoded video frame: on the GPU (VAAPI) or in system memory.
     * A GPU frame is copied out only when it is shown (tav_video), into
     * `sw`, whose buffers are kept from frame to frame. */
    AVFrame *vlast;
    /* Output buffers whose black bars are already drawn for the current
     * picture geometry (the bars never change while it stays the same). */
    uint8_t *barred[16];
    int nbarred, bar_key[3];
    /* audio output */
    SwrContext *swr;
    int out_rate, out_ch;
    uint8_t *abuf;
    int abuf_frames;
    int perm[8];
    int64_t vpts_us, apts_us;
    /* For the information panel. */
    int64_t frames_decoded, gpu_frames;
    int last_format, last_sw_format;
    char hw_driver[160];
};

static void err_str(int e, char *err, int len) {
    if (err && len > 0)
        av_strerror(e, err, len);
}

static enum AVPixelFormat get_hw_format(AVCodecContext *ctx, const enum AVPixelFormat *fmts) {
    for (const enum AVPixelFormat *p = fmts; *p != AV_PIX_FMT_NONE; p++)
        if (*p == AV_PIX_FMT_VAAPI)
            return *p;
    /* The GPU can't decode this one: let FFmpeg fall back to software. */
    struct tav *t = ctx->opaque;
    t->hw_active = 0;
    return fmts[0] == AV_PIX_FMT_VAAPI ? fmts[1] : fmts[0];
}

static int open_decoder(struct tav *t, int idx, AVCodecContext **out, int hwaccel) {
    AVStream *st = t->fmt->streams[idx];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec)
        return AVERROR_DECODER_NOT_FOUND;
    AVCodecContext *c = avcodec_alloc_context3(codec);
    if (!c)
        return AVERROR(ENOMEM);
    int r = avcodec_parameters_to_context(c, st->codecpar);
    if (r < 0)
        goto fail;
    c->pkt_timebase = st->time_base;
    c->opaque = t;
    if (st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO) {
        c->thread_count = 0; /* as many as there are cores */
        if (hwaccel && av_hwdevice_ctx_create(&t->hw, AV_HWDEVICE_TYPE_VAAPI, NULL, NULL, 0) == 0) {
            c->hw_device_ctx = av_buffer_ref(t->hw);
            c->get_format = get_hw_format;
            /* The last frame stays referenced (vlast) while the next ones
             * decode: room for it in the surface pool. */
            c->extra_hw_frames = 2;
            t->hw_active = 1;
        }
    }
    r = avcodec_open2(c, codec, NULL);
    if (r < 0)
        goto fail;
    *out = c;
    return 0;
fail:
    avcodec_free_context(&c);
    return r;
}

tav *tav_open(const char *url, int hwaccel, char *err, int errlen) {
    struct tav *t = calloc(1, sizeof *t);
    if (!t) {
        err_str(AVERROR(ENOMEM), err, errlen);
        return NULL;
    }
    t->vi = t->ai = -1;
    int r = avformat_open_input(&t->fmt, url, NULL, NULL);
    if (r < 0)
        goto fail;
    r = avformat_find_stream_info(t->fmt, NULL);
    if (r < 0)
        goto fail;
    t->vi = av_find_best_stream(t->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    t->ai = av_find_best_stream(t->fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    if (t->vi < 0)
        t->vi = -1;
    if (t->ai < 0)
        t->ai = -1;
    /* Cover art is a "video" stream of one picture: not video. */
    if (t->vi >= 0 && (t->fmt->streams[t->vi]->disposition & AV_DISPOSITION_ATTACHED_PIC))
        t->vi = -1;
    if (t->vi < 0 && t->ai < 0) {
        r = AVERROR_STREAM_NOT_FOUND;
        goto fail;
    }
    if (t->vi >= 0 && (r = open_decoder(t, t->vi, &t->vdec, hwaccel)) < 0)
        goto fail;
    if (t->ai >= 0 && (r = open_decoder(t, t->ai, &t->adec, 0)) < 0)
        goto fail;
    for (unsigned i = 0; i < t->fmt->nb_streams; i++)
        if ((int)i != t->vi && (int)i != t->ai)
            t->fmt->streams[i]->discard = AVDISCARD_ALL;
    t->pkt = av_packet_alloc();
    t->frame = av_frame_alloc();
    t->sw = av_frame_alloc();
    t->vlast = av_frame_alloc();
    if (!t->pkt || !t->frame || !t->sw || !t->vlast) {
        r = AVERROR(ENOMEM);
        goto fail;
    }
    t->vpts_us = t->apts_us = AV_NOPTS_VALUE;
    t->last_format = t->last_sw_format = AV_PIX_FMT_NONE;
    if (t->hw) {
        /* Which VA-API driver (and so which GPU) decodes: libva's own
         * description, asked at run time so libva stays optional. */
        AVHWDeviceContext *dev = (AVHWDeviceContext *)t->hw->data;
        void *display = dev->hwctx ? *(void **)dev->hwctx : NULL;
        void *va = dlopen("libva.so.2", RTLD_LAZY | RTLD_NOLOAD);
        if (!va)
            va = dlopen("libva.so.2", RTLD_LAZY);
        const char *(*vendor)(void *) = va ? (const char *(*)(void *))dlsym(va, "vaQueryVendorString") : NULL;
        if (vendor && display)
            snprintf(t->hw_driver, sizeof t->hw_driver, "%s", vendor(display));
    }
    return t;
fail:
    err_str(r, err, errlen);
    tav_close(t);
    return NULL;
}

void tav_close(tav *t) {
    if (!t)
        return;
    avcodec_free_context(&t->vdec);
    avcodec_free_context(&t->adec);
    av_buffer_unref(&t->hw);
    avformat_close_input(&t->fmt);
    av_packet_free(&t->pkt);
    av_frame_free(&t->frame);
    av_frame_free(&t->sw);
    av_frame_free(&t->vlast);
    sws_freeContext(t->sws);
    swr_free(&t->swr);
    av_free(t->abuf);
    free(t);
}

void tav_info(tav *t, struct tav_info *i) {
    memset(i, 0, sizeof *i);
    i->duration_us = t->fmt->duration > 0 ? t->fmt->duration : 0;
    i->hw = t->hw_active;
    if (t->vi >= 0) {
        AVStream *st = t->fmt->streams[t->vi];
        AVRational r = st->avg_frame_rate.num ? st->avg_frame_rate : st->r_frame_rate;
        i->width = st->codecpar->width;
        i->height = st->codecpar->height;
        i->fps_num = r.num;
        i->fps_den = r.den;
        i->transfer = st->codecpar->color_trc == AVCOL_TRC_SMPTE2084 ? 1
                    : st->codecpar->color_trc == AVCOL_TRC_ARIB_STD_B67 ? 2 : 0;
        snprintf(i->video_codec, sizeof i->video_codec, "%s", avcodec_get_name(st->codecpar->codec_id));
    }
    if (t->ai >= 0) {
        AVStream *st = t->fmt->streams[t->ai];
        i->audio_channels = st->codecpar->ch_layout.nb_channels;
        i->audio_rate = st->codecpar->sample_rate;
        snprintf(i->audio_codec, sizeof i->audio_codec, "%s", avcodec_get_name(st->codecpar->codec_id));
        AVDictionaryEntry *lang = av_dict_get(st->metadata, "language", NULL, 0);
        if (lang)
            snprintf(i->audio_lang, sizeof i->audio_lang, "%s", lang->value);
    }
    AVDictionaryEntry *title = av_dict_get(t->fmt->metadata, "title", NULL, 0);
    if (title)
        snprintf(i->title, sizeof i->title, "%s", title->value);

    snprintf(i->container, sizeof i->container, "%s",
             t->fmt->iformat->long_name ? t->fmt->iformat->long_name : t->fmt->iformat->name);
    i->bitrate = t->fmt->bit_rate;
    for (unsigned s = 0; s < t->fmt->nb_streams; s++) {
        enum AVMediaType type = t->fmt->streams[s]->codecpar->codec_type;
        i->audio_tracks += type == AVMEDIA_TYPE_AUDIO;
        i->subtitle_tracks += type == AVMEDIA_TYPE_SUBTITLE;
    }
    if (t->vi >= 0) {
        AVCodecParameters *p = t->fmt->streams[t->vi]->codecpar;
        const char *prof = avcodec_profile_name(p->codec_id, p->profile);
        snprintf(i->video_profile, sizeof i->video_profile, "%s", prof ? prof : "");
        const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(p->format);
        snprintf(i->pixel_format, sizeof i->pixel_format, "%s", d ? d->name : "");
        i->bit_depth = d ? d->comp[0].depth : 0;
        const char *n = av_color_primaries_name(p->color_primaries);
        snprintf(i->primaries, sizeof i->primaries, "%s", n && p->color_primaries != AVCOL_PRI_UNSPECIFIED ? n : "");
        n = av_color_transfer_name(p->color_trc);
        snprintf(i->transfer_name, sizeof i->transfer_name, "%s", n && p->color_trc != AVCOL_TRC_UNSPECIFIED ? n : "");
        snprintf(i->range, sizeof i->range, "%s", p->color_range == AVCOL_RANGE_JPEG ? "full" : p->color_range == AVCOL_RANGE_MPEG ? "limited" : "");
        i->video_bitrate = p->bit_rate;
        i->decode_threads = t->vdec ? t->vdec->thread_count : 0;
        i->hw = t->hw_active && (t->frames_decoded == 0 || t->last_format == AV_PIX_FMT_VAAPI);
        snprintf(i->hw_driver, sizeof i->hw_driver, "%s", i->hw ? t->hw_driver : "");
        n = t->last_format != AV_PIX_FMT_NONE ? av_get_pix_fmt_name(t->last_format) : NULL;
        snprintf(i->frame_format, sizeof i->frame_format, "%s", n ? n : "");
        n = t->last_sw_format != AV_PIX_FMT_NONE ? av_get_pix_fmt_name(t->last_sw_format) : NULL;
        snprintf(i->frame_sw_format, sizeof i->frame_sw_format, "%s", n ? n : "");
        i->frames_decoded = t->frames_decoded;
        i->gpu_frames = t->gpu_frames;
    }
    if (t->ai >= 0) {
        AVCodecParameters *p = t->fmt->streams[t->ai]->codecpar;
        const char *prof = avcodec_profile_name(p->codec_id, p->profile);
        snprintf(i->audio_profile, sizeof i->audio_profile, "%s", prof ? prof : "");
        av_channel_layout_describe(&p->ch_layout, i->audio_layout, sizeof i->audio_layout);
        const char *f = av_get_sample_fmt_name(p->format);
        snprintf(i->audio_sample_format, sizeof i->audio_sample_format, "%s", f ? f : "");
        i->audio_bitrate = p->bit_rate;
    }
}

int tav_set_video_output(tav *t, int w, int h) {
    t->out_w = w;
    t->out_h = h;
    return 0;
}

int tav_set_audio_output(tav *t, int rate, int channels) {
    if (t->ai < 0)
        return 0;
    AVChannelLayout out;
    /* Orders as FFmpeg has them; tav_audio permutes them into ALSA's. */
    if (channels >= 8)
        out = (AVChannelLayout)AV_CHANNEL_LAYOUT_7POINT1;
    else if (channels >= 6)
        out = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1_BACK;
    else
        out = (AVChannelLayout)AV_CHANNEL_LAYOUT_STEREO;
    swr_free(&t->swr);
    int r = swr_alloc_set_opts2(&t->swr, &out, AV_SAMPLE_FMT_S16, rate, &t->adec->ch_layout, t->adec->sample_fmt,
                                t->adec->sample_rate, 0, NULL);
    if (r < 0 || (r = swr_init(t->swr)) < 0)
        return r;
    t->out_rate = rate;
    t->out_ch = out.nb_channels;
    /* FFmpeg: FL FR FC LFE BL BR [SL SR]. ALSA (HDA/HDMI): FL FR RL RR FC LFE [SL SR]. */
    static const int p6[8] = {0, 1, 4, 5, 2, 3, 6, 7};
    for (int c = 0; c < 8; c++)
        t->perm[c] = t->out_ch >= 6 ? p6[c] : c;
    return t->out_ch;
}

static int64_t to_us(tav *t, int idx, int64_t ts) {
    if (ts == AV_NOPTS_VALUE)
        return AV_NOPTS_VALUE;
    return av_rescale_q(ts, t->fmt->streams[idx]->time_base, AV_TIME_BASE_Q);
}

/* Try to take one frame out of a decoder: 1 got one, 0 needs input or is
 * drained, <0 a decoding error. */
static int receive(tav *t, AVCodecContext *c, int idx, int64_t *pts_us) {
    int r = avcodec_receive_frame(c, t->frame);
    if (r == AVERROR(EAGAIN) || r == AVERROR_EOF)
        return 0;
    if (r < 0)
        return r;
    *pts_us = to_us(t, idx, t->frame->best_effort_timestamp);
    return 1;
}

int tav_next(tav *t, int64_t *pts_us) {
    for (;;) {
        /* Drain what the decoders already have. */
        if (t->vdec) {
            int r = receive(t, t->vdec, t->vi, pts_us);
            if (r < 0)
                return r;
            if (r == 1) {
                av_frame_unref(t->vlast);
                t->frames_decoded++;
                t->last_format = t->frame->format;
                t->gpu_frames += t->frame->format == AV_PIX_FMT_VAAPI;
                /* GPU frames stay on the GPU until shown (tav_video). */
                av_frame_move_ref(t->vlast, t->frame);
                t->vpts_us = *pts_us;
                return TAV_VIDEO;
            }
        }
        if (t->adec) {
            int r = receive(t, t->adec, t->ai, pts_us);
            if (r < 0)
                return r;
            if (r == 1) {
                t->apts_us = *pts_us;
                return TAV_AUDIO;
            }
        }
        if (t->eof_sent)
            return TAV_EOF;
        int r = av_read_frame(t->fmt, t->pkt);
        if (r == AVERROR_EOF) {
            /* Flush the decoders: the last frames come out above. */
            if (t->vdec)
                avcodec_send_packet(t->vdec, NULL);
            if (t->adec)
                avcodec_send_packet(t->adec, NULL);
            t->eof_sent = 1;
            continue;
        }
        if (r < 0)
            return r;
        AVCodecContext *c = t->pkt->stream_index == t->vi ? t->vdec : t->pkt->stream_index == t->ai ? t->adec : NULL;
        if (c) {
            r = avcodec_send_packet(c, t->pkt);
            if (r < 0 && r != AVERROR(EAGAIN) && r != AVERROR_INVALIDDATA) {
                av_packet_unref(t->pkt);
                return r;
            }
        }
        av_packet_unref(t->pkt);
    }
}

/* The shown frame in system memory: a GPU frame is copied out into `sw`,
 * reusing its buffers while the size and format stay the same. */
static AVFrame *shown_frame(tav *t) {
    AVFrame *f = t->vlast;
    if (f->format != AV_PIX_FMT_VAAPI)
        return f;
    if (t->sw->buf[0] && (t->sw->width != f->width || t->sw->height != f->height))
        av_frame_unref(t->sw);
    int e = av_hwframe_transfer_data(t->sw, f, 0);
    if (e < 0 && t->sw->buf[0]) {
        /* Its format changed (8 to 10-bit): allocate anew. */
        av_frame_unref(t->sw);
        e = av_hwframe_transfer_data(t->sw, f, 0);
    }
    if (e < 0)
        return NULL;
    av_frame_copy_props(t->sw, f);
    t->last_sw_format = t->sw->format;
    return t->sw;
}

/* swscale's YUV matrix for a frame; SD and HD differ when unspecified. */
static int sws_matrix(const AVFrame *f) {
    switch (f->colorspace) {
    case AVCOL_SPC_BT709:
        return SWS_CS_ITU709;
    case AVCOL_SPC_BT2020_NCL:
    case AVCOL_SPC_BT2020_CL:
        return SWS_CS_BT2020;
    case AVCOL_SPC_SMPTE170M:
    case AVCOL_SPC_BT470BG:
        return SWS_CS_ITU601;
    case AVCOL_SPC_SMPTE240M:
        return SWS_CS_SMPTE240M;
    case AVCOL_SPC_FCC:
        return SWS_CS_FCC;
    default:
        return f->height >= 720 ? SWS_CS_ITU709 : SWS_CS_ITU601;
    }
}

/* The scaler for this frame and output size: made again only when one of
 * them changes; its slices run on every core. */
static struct SwsContext *scaler(tav *t, const AVFrame *f, int w, int h) {
    int full = f->color_range == AVCOL_RANGE_JPEG;
    int key[7] = {f->width, f->height, f->format, sws_matrix(f), full, w, h};
    if (t->sws && !memcmp(key, t->sws_key, sizeof key))
        return t->sws;
    sws_freeContext(t->sws);
    struct SwsContext *c = t->sws = sws_alloc_context();
    if (!c)
        return NULL;
    av_opt_set_int(c, "srcw", f->width, 0);
    av_opt_set_int(c, "srch", f->height, 0);
    av_opt_set_int(c, "src_format", f->format, 0);
    av_opt_set_int(c, "dstw", w, 0);
    av_opt_set_int(c, "dsth", h, 0);
    av_opt_set_int(c, "dst_format", AV_PIX_FMT_BGR0, 0);
    av_opt_set_int(c, "sws_flags", SWS_BILINEAR, 0);
    av_opt_set_int(c, "threads", 0, 0); /* as many as there are cores */
    if (sws_init_context(c, NULL, NULL) < 0) {
        sws_freeContext(c);
        t->sws = NULL;
        return NULL;
    }
    const int *coefs = sws_getCoefficients(key[3]);
    sws_setColorspaceDetails(c, coefs, full, sws_getCoefficients(SWS_CS_DEFAULT), 1, 0, 1 << 16, 1 << 16);
    memcpy(t->sws_key, key, sizeof key);
    return c;
}

static void no_free(void *opaque, uint8_t *data) {
    (void)opaque;
    (void)data;
}

int tav_video(tav *t, uint8_t *dst, int stride) {
    if (!t->vlast->width || !t->out_w)
        return -1;
    AVFrame *f = shown_frame(t);
    if (!f)
        return -1;
    /* Fit the picture in the output, keeping its shape (sample aspect
     * included); black bars fill the rest. */
    AVRational sar = f->sample_aspect_ratio.num ? f->sample_aspect_ratio : (AVRational){1, 1};
    double aspect = (double)f->width * sar.num / ((double)f->height * sar.den);
    int w = t->out_w, h = (int)(t->out_w / aspect + 0.5);
    if (h > t->out_h) {
        h = t->out_h;
        w = (int)(t->out_h * aspect + 0.5);
    }
    w &= ~1;
    h &= ~1;
    int x0 = (t->out_w - w) / 2, y0 = (t->out_h - h) / 2;
    struct SwsContext *sws = scaler(t, f, w, h);
    if (!sws)
        return -1;
    /* Black bars (top/bottom, left/right), once per output buffer while
     * the geometry stays the same. */
    int bar_key[3] = {w, h, stride};
    if (memcmp(bar_key, t->bar_key, sizeof bar_key)) {
        memcpy(t->bar_key, bar_key, sizeof bar_key);
        t->nbarred = 0;
    }
    int barred = 0;
    for (int i = 0; i < t->nbarred; i++)
        barred |= t->barred[i] == dst;
    if (!barred) {
        for (int y = 0; y < t->out_h; y++) {
            uint32_t *row = (uint32_t *)(dst + (size_t)y * stride);
            if (y < y0 || y >= y0 + h) {
                memset(row, 0, (size_t)t->out_w * 4);
            } else {
                memset(row, 0, (size_t)x0 * 4);
                memset(row + x0 + w, 0, (size_t)(t->out_w - x0 - w) * 4);
            }
        }
        if (t->nbarred < (int)(sizeof t->barred / sizeof t->barred[0]))
            t->barred[t->nbarred++] = dst;
    }
    /* The picture, straight into `dst`: a frame that wraps it (no copy, no
     * free) so swscale's threaded frame API can write there. */
    AVFrame *out = av_frame_alloc();
    if (!out)
        return -1;
    out->width = w;
    out->height = h;
    out->format = AV_PIX_FMT_BGR0;
    out->data[0] = dst + (size_t)y0 * stride + (size_t)x0 * 4;
    out->linesize[0] = stride;
    out->buf[0] = av_buffer_create(out->data[0], (size_t)stride * h, no_free, NULL, 0);
    int r = out->buf[0] ? sws_scale_frame(sws, out, f) : AVERROR(ENOMEM);
    av_frame_free(&out);
    return r < 0 ? r : 0;
}

int tav_audio(tav *t, const int16_t **data) {
    if (!t->swr)
        return -1;
    int max = swr_get_out_samples(t->swr, t->frame->nb_samples);
    if (max > t->abuf_frames) {
        av_free(t->abuf);
        t->abuf = av_malloc((size_t)max * t->out_ch * 2);
        t->abuf_frames = t->abuf ? max : 0;
        if (!t->abuf)
            return AVERROR(ENOMEM);
    }
    uint8_t *out[1] = {t->abuf};
    int n = swr_convert(t->swr, out, max, (const uint8_t **)t->frame->extended_data, t->frame->nb_samples);
    av_frame_unref(t->frame);
    if (n < 0)
        return n;
    if (t->out_ch >= 6) {
        int16_t *s = (int16_t *)t->abuf, tmp[8];
        for (int i = 0; i < n; i++, s += t->out_ch) {
            for (int c = 0; c < t->out_ch; c++)
                tmp[c] = s[t->perm[c]];
            memcpy(s, tmp, (size_t)t->out_ch * 2);
        }
    }
    *data = (const int16_t *)t->abuf;
    return n;
}

int tav_seek(tav *t, int64_t us) {
    int r = avformat_seek_file(t->fmt, -1, INT64_MIN, us, us, 0);
    if (r < 0)
        return r;
    if (t->vdec)
        avcodec_flush_buffers(t->vdec);
    if (t->adec)
        avcodec_flush_buffers(t->adec);
    if (t->swr) {
        /* Drop what was buffered for the old position. */
        swr_close(t->swr);
        swr_init(t->swr);
    }
    av_frame_unref(t->vlast);
    t->vpts_us = t->apts_us = AV_NOPTS_VALUE;
    t->eof_sent = 0;
    return 0;
}

/* ------------------------------------------------------------- ALSA ---- */

struct tav_pcm {
    snd_pcm_t *pcm;
    int rate, channels;
};

tav_pcm *tav_pcm_open(const char *dev, int rate, int channels, char *err, int errlen) {
    snd_pcm_t *pcm;
    int r = snd_pcm_open(&pcm, dev, SND_PCM_STREAM_PLAYBACK, 0);
    if (r < 0) {
        snprintf(err, errlen, "%s", snd_strerror(r));
        return NULL;
    }
    /* 200 ms of buffer: enough to ride over a slow decode, short enough
     * that pause and seek answer at once. */
    r = snd_pcm_set_params(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED, channels, rate, 1, 200000);
    if (r < 0) {
        snprintf(err, errlen, "%s", snd_strerror(r));
        snd_pcm_close(pcm);
        return NULL;
    }
    struct tav_pcm *p = calloc(1, sizeof *p);
    if (!p) {
        snprintf(err, errlen, "out of memory");
        snd_pcm_close(pcm);
        return NULL;
    }
    p->pcm = pcm;
    p->rate = rate;
    p->channels = channels;
    return p;
}

int tav_pcm_write(tav_pcm *p, const int16_t *data, int frames) {
    while (frames > 0) {
        snd_pcm_sframes_t n = snd_pcm_writei(p->pcm, data, frames);
        if (n < 0) {
            n = snd_pcm_recover(p->pcm, (int)n, 1);
            if (n < 0)
                return (int)n;
            continue;
        }
        data += n * p->channels;
        frames -= (int)n;
    }
    return 0;
}

int64_t tav_pcm_delay_us(tav_pcm *p) {
    snd_pcm_sframes_t d = 0;
    if (snd_pcm_delay(p->pcm, &d) < 0 || d < 0)
        return 0;
    return (int64_t)d * 1000000 / p->rate;
}

void tav_pcm_drop(tav_pcm *p) {
    snd_pcm_drop(p->pcm);
    snd_pcm_prepare(p->pcm);
}

void tav_pcm_drain(tav_pcm *p) {
    snd_pcm_drain(p->pcm);
}

void tav_pcm_close(tav_pcm *p) {
    if (!p)
        return;
    snd_pcm_close(p->pcm);
    free(p);
}

void tav_strerror(int e, char *buf, int len) {
    av_strerror(e, buf, len);
}
