/* Tone mapping HDR video to SDR on the CPU.
 *
 * swscale turns each frame into RGB48, still PQ- or HLG-encoded. Per pixel:
 * each channel to linear light (a table), HLG's system gamma (OOTF) on the
 * pixel's luminance, the curve applied to the brightest channel (one gain
 * for all three, so hues don't shift as highlights are compressed),
 * BT.2020 to BT.709 primaries, then encoded for a gamma 2.4 (BT.1886)
 * screen (a table). Tables are indexed by square roots, which spend their
 * entries where the eye needs them: in the dark.
 *
 * The curves map the content's brightness, up to its peak, onto the SDR
 * screen, where 100% stands for diffuse white (203 nits, BT.2408):
 *   Natural    BT.2390's EETF, in PQ space: exact up to a knee, then a
 *              smooth roll-off that reaches the screen's white at the
 *              content's peak.
 *   Bright     Natural on the picture brightened by half, for a bright
 *              room.
 *   Filmic     John Hable's filmic curve: a toe and a shoulder.
 *   Reference  Exact up to diffuse white, clipped above. */

#include "tonemap.h"

#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <unistd.h>

#define N 4096

struct tone_map {
    int profile, transfer, bt2020;
    double peak;
    float lin[N];      /* code >> 4 -> PQ: nits; HLG: scene light 0..1 */
    float hlg[N];      /* sqrt(scene luminance) -> nits per unit of scene light */
    float gain[N];     /* sqrt(nits / 10000) of the brightest channel -> gain */
    uint8_t oetf[N];   /* sqrt(linear 0..1) -> 8-bit gamma 2.4 */
    float mat[9];      /* BT.2020 -> BT.709 */
};

/* SMPTE ST 2084 (PQ). */
static const double M1 = 2610.0 / 16384, M2 = 2523.0 / 4096 * 128, C1 = 3424.0 / 4096, C2 = 2413.0 / 4096 * 32,
                    C3 = 2392.0 / 4096 * 32;

static double pq_to_nits(double e) {
    double p = pow(fmax(e, 0), 1 / M2);
    return 10000 * pow(fmax(p - C1, 0) / (C2 - C3 * p), 1 / M1);
}

static double nits_to_pq(double l) {
    double y = pow(fmax(l, 0) / 10000, M1);
    return pow((C1 + C2 * y) / (1 + C3 * y), M2);
}

/* ARIB STD-B67 (HLG): signal to scene light, 0..1. */
static double hlg_to_scene(double e) {
    const double a = 0.17883277, b = 0.28466892, c = 0.55991073;
    return e <= 0.5 ? e * e / 3 : (exp((e - c) / a) + b) / 12;
}

/* BT.2390 EETF onto a screen whose white is TONE_SDR_WHITE. */
static double bt2390(double l, double peak) {
    const double target = TONE_SDR_WHITE;
    if (peak <= target)
        return fmin(l / target, 1);
    double pw = nits_to_pq(peak);
    double e1 = nits_to_pq(l) / pw, max_lum = nits_to_pq(target) / pw, ks = 1.5 * max_lum - 0.5;
    if (e1 >= 1)
        return 1;
    double e2 = e1;
    if (e1 > ks) {
        double t = (e1 - ks) / (1 - ks), t2 = t * t, t3 = t2 * t;
        e2 = (2 * t3 - 3 * t2 + 1) * ks + (t3 - 2 * t2 + t) * (1 - ks) + (-2 * t3 + 3 * t2) * max_lum;
    }
    return fmin(pq_to_nits(e2 * pw) / target, 1);
}

static double hable(double x) {
    const double a = 0.15, b = 0.50, c = 0.10, d = 0.20, e = 0.02, f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

double tone_curve(int profile, double l, double peak) {
    if (l <= 0)
        return 0;
    switch (profile) {
    case TONE_BRIGHT:
        return bt2390(l * 1.5, peak * 1.5);
    case TONE_FILMIC: {
        /* Hable's exposure: diffuse white at 2. */
        double x = l / TONE_SDR_WHITE * 2, w = fmax(peak, TONE_SDR_WHITE) / TONE_SDR_WHITE * 2;
        return fmin(hable(x) / hable(w), 1);
    }
    case TONE_REFERENCE:
        return fmin(l / TONE_SDR_WHITE, 1);
    default:
        return bt2390(l, peak);
    }
}

struct tone_map *tone_new(void) {
    struct tone_map *m = calloc(1, sizeof *m);
    if (m)
        m->profile = -1;
    return m;
}

void tone_free(struct tone_map *m) {
    free(m);
}

void tone_setup(struct tone_map *m, int profile, int transfer, double peak, int bt2020) {
    if (transfer == TONE_HLG)
        peak = 1000; /* HLG's reference display */
    peak = fmin(fmax(peak, TONE_SDR_WHITE), 10000);
    if (m->profile == profile && m->transfer == transfer && m->peak == peak && m->bt2020 == bt2020)
        return;
    m->profile = profile;
    m->transfer = transfer;
    m->peak = peak;
    m->bt2020 = bt2020;
    for (int i = 0; i < N; i++) {
        double e = (i + 0.5) / N;
        m->lin[i] = (float)(transfer == TONE_HLG ? hlg_to_scene(e) : pq_to_nits(e));
        /* HLG's OOTF for a 1000-nit screen: nits = 1000 * Ys^0.2 * E. */
        double s = (double)i / (N - 1), ys = s * s;
        m->hlg[i] = (float)(1000 * pow(ys, 0.2));
        /* The gain bringing the brightest channel down (or up) the curve. */
        double nits = fmax(ys * 10000, 1e-3);
        m->gain[i] = (float)(tone_curve(profile, nits, peak) / nits);
        /* Linear (0..1) to a gamma 2.4 screen. */
        double v = 255 * pow(ys, 1 / 2.4) + 0.5;
        m->oetf[i] = (uint8_t)(v > 255 ? 255 : v);
    }
    static const float to709[9] = {1.6605f, -0.5876f, -0.0728f, -0.1246f, 1.1329f, -0.0083f, -0.0182f, -0.1006f, 1.1187f};
    static const float same[9] = {1, 0, 0, 0, 1, 0, 0, 0, 1};
    for (int i = 0; i < 9; i++)
        m->mat[i] = bt2020 ? to709[i] : same[i];
}

static inline int sq_index(float x) {
    if (!(x > 0))
        return 0;
    int i = (int)(sqrtf(x) * (N - 1) + 0.5f);
    return i > N - 1 ? N - 1 : i;
}

struct job {
    const struct tone_map *m;
    const uint16_t *src;
    int src_stride;
    uint8_t *dst;
    int dst_stride, w, y0, y1;
};

static void *rows(void *arg) {
    const struct job *j = arg;
    const struct tone_map *m = j->m;
    const float *k = m->mat;
    int hlg = m->transfer == TONE_HLG;
    for (int y = j->y0; y < j->y1; y++) {
        const uint16_t *s = j->src + (size_t)y * j->src_stride;
        uint32_t *d = (uint32_t *)(j->dst + (size_t)y * j->dst_stride);
        for (int x = 0; x < j->w; x++, s += 3) {
            float r = m->lin[s[0] >> 4], g = m->lin[s[1] >> 4], b = m->lin[s[2] >> 4];
            if (hlg) {
                float o = m->hlg[sq_index(0.2627f * r + 0.6780f * g + 0.0593f * b)];
                r *= o, g *= o, b *= o;
            }
            float mx = r > g ? r : g;
            mx = mx > b ? mx : b;
            float gain = m->gain[sq_index(mx * 1e-4f)];
            r *= gain, g *= gain, b *= gain;
            float r2 = k[0] * r + k[1] * g + k[2] * b;
            float g2 = k[3] * r + k[4] * g + k[5] * b;
            float b2 = k[6] * r + k[7] * g + k[8] * b;
            d[x] = (uint32_t)m->oetf[sq_index(r2 < 1 ? r2 : 1)] << 16 | (uint32_t)m->oetf[sq_index(g2 < 1 ? g2 : 1)] << 8 |
                   m->oetf[sq_index(b2 < 1 ? b2 : 1)];
        }
    }
    return NULL;
}

void tone_apply(const struct tone_map *m, const uint16_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h) {
    enum { MAX_THREADS = 16 };
    long cores = sysconf(_SC_NPROCESSORS_ONLN);
    int n = cores < 1 ? 1 : cores > MAX_THREADS ? MAX_THREADS : (int)cores;
    if (n > h / 16)
        n = h / 16 > 0 ? h / 16 : 1;
    struct job jobs[MAX_THREADS];
    pthread_t th[MAX_THREADS];
    int started[MAX_THREADS] = {0};
    for (int i = 0; i < n; i++) {
        jobs[i] = (struct job){m, src, src_stride, dst, dst_stride, w, h * i / n, h * (i + 1) / n};
        /* The last slice on this thread; others on their own (or here, if
         * a thread can't start). */
        if (i < n - 1 && pthread_create(&th[i], NULL, rows, &jobs[i]) == 0)
            started[i] = 1;
        else if (i < n - 1)
            rows(&jobs[i]);
    }
    rows(&jobs[n - 1]);
    for (int i = 0; i < n - 1; i++)
        if (started[i])
            pthread_join(th[i], NULL);
}

void tone_pack10(const uint16_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h) {
    for (int y = 0; y < h; y++) {
        const uint16_t *s = src + (size_t)y * src_stride;
        uint32_t *d = (uint32_t *)(dst + (size_t)y * dst_stride);
        for (int x = 0; x < w; x++, s += 3)
            d[x] = (uint32_t)(s[0] >> 6) << 20 | (uint32_t)(s[1] >> 6) << 10 | (uint32_t)(s[2] >> 6);
    }
}

static double hlg_from_scene(double e) {
    const double a = 0.17883277, b = 0.28466892, c = 0.55991073;
    return e <= 1.0 / 12 ? sqrt(3 * fmax(e, 0)) : a * log(12 * e - b) + c;
}

void tone_sdr_in_hdr(int transfer, uint8_t r, uint8_t g, uint8_t b, uint16_t out[3]) {
    double lr = pow(r / 255.0, 2.4), lg = pow(g / 255.0, 2.4), lb = pow(b / 255.0, 2.4);
    /* BT.709 to BT.2020 (BT.2087). */
    double c[3] = {0.6274 * lr + 0.3293 * lg + 0.0433 * lb, 0.0691 * lr + 0.9195 * lg + 0.0114 * lb,
                   0.0164 * lr + 0.0880 * lg + 0.8956 * lb};
    for (int i = 0; i < 3; i++) {
        /* HLG scene light 0.2647 encodes to 75%. */
        double v = transfer == TONE_HLG ? hlg_from_scene(c[i] * 0.2647) : nits_to_pq(c[i] * TONE_SDR_WHITE);
        v = v * 1023 + 0.5;
        out[i] = (uint16_t)(v > 1023 ? 1023 : v < 0 ? 0 : v);
    }
}
