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
 *   Reference  Exact up to diffuse white, clipped above.
 *
 * The 8-bit output is dithered (an 8x8 ordered pattern): smooth gradients
 * of the 10-bit source would otherwise band. Rows are split over a pool of
 * threads made once per tone_map. */

#include "tonemap.h"

#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <unistd.h>

#define N 4096
#define MAX_THREADS 16

struct tone_map;

/* A slice of rows for one thread. */
struct job {
    const struct tone_map *m;
    const uint16_t *src;
    int src_stride;
    uint8_t *dst;
    int dst_stride, w, y0, y1;
};

/* Threads that wait for slices of each frame: `round` bumped with new
 * jobs, `left` counting the workers not done with them yet. */
struct pool {
    pthread_mutex_t mu;
    pthread_cond_t go, done;
    pthread_t th[MAX_THREADS];
    struct job jobs[MAX_THREADS];
    int workers, left, quit;
    uint64_t round;
};

struct tone_map {
    int profile, transfer, bt2020;
    double peak;
    float lin[N];      /* code >> 4 -> PQ: nits; HLG: scene light 0..1 */
    float hlg[N];      /* sqrt(scene luminance) -> nits per unit of scene light */
    float gain[N];     /* sqrt(nits / 10000) of the brightest channel -> gain */
    uint16_t oetf[N];  /* sqrt(linear 0..1) -> gamma 2.4, 8-bit code * 256 */
    float mat[9];      /* BT.2020 -> BT.709 */
    struct pool *pool; /* made on the first frame */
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

static void pool_free(struct pool *p);

void tone_free(struct tone_map *m) {
    if (!m)
        return;
    pool_free(m->pool);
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
        /* Linear (0..1) to a gamma 2.4 screen, with 8 bits below the
         * output's for the dither to round. */
        double v = 255 * 256 * pow(ys, 1 / 2.4) + 0.5;
        m->oetf[i] = (uint16_t)(v > 255 * 256 ? 255 * 256 : v);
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

/* An 8x8 Bayer matrix, as thresholds 0..255 (in 1/256 of an output step). */
static const uint8_t bayer[8][8] = {
    {2, 130, 34, 162, 10, 138, 42, 170},   {194, 66, 226, 98, 202, 74, 234, 106},
    {50, 178, 18, 146, 58, 186, 26, 154},  {242, 114, 210, 82, 250, 122, 218, 90},
    {14, 142, 46, 174, 6, 134, 38, 166},   {206, 78, 238, 110, 198, 70, 230, 102},
    {62, 190, 30, 158, 54, 182, 22, 150},  {254, 126, 222, 94, 246, 118, 214, 86},
};

/* A channel's 8-bit code: the table's, plus the pixel's threshold,
 * truncated (on average, the exact value). */
static inline uint32_t dither(const struct tone_map *m, float v, unsigned th) {
    return (m->oetf[sq_index(v < 1 ? v : 1)] + th) >> 8;
}

static void rows(const struct job *j) {
    const struct tone_map *m = j->m;
    const float *k = m->mat;
    int hlg = m->transfer == TONE_HLG;
    for (int y = j->y0; y < j->y1; y++) {
        const uint16_t *s = j->src + (size_t)y * j->src_stride;
        uint32_t *d = (uint32_t *)(j->dst + (size_t)y * j->dst_stride);
        const uint8_t *th = bayer[y & 7];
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
            unsigned t = th[x & 7];
            d[x] = dither(m, r2, t) << 16 | dither(m, g2, t) << 8 | dither(m, b2, t);
        }
    }
}

struct worker {
    struct pool *p;
    int i;
};

static void *work(void *arg) {
    struct pool *p = ((struct worker *)arg)->p;
    int i = ((struct worker *)arg)->i;
    free(arg);
    uint64_t seen = 0;
    pthread_mutex_lock(&p->mu);
    for (;;) {
        while (!p->quit && p->round == seen)
            pthread_cond_wait(&p->go, &p->mu);
        if (p->quit)
            break;
        seen = p->round;
        struct job j = p->jobs[i];
        pthread_mutex_unlock(&p->mu);
        rows(&j);
        pthread_mutex_lock(&p->mu);
        if (--p->left == 0)
            pthread_cond_signal(&p->done);
    }
    pthread_mutex_unlock(&p->mu);
    return NULL;
}

static void pool_free(struct pool *p) {
    if (!p)
        return;
    pthread_mutex_lock(&p->mu);
    p->quit = 1;
    pthread_cond_broadcast(&p->go);
    pthread_mutex_unlock(&p->mu);
    for (int i = 0; i < p->workers; i++)
        pthread_join(p->th[i], NULL);
    pthread_cond_destroy(&p->go);
    pthread_cond_destroy(&p->done);
    pthread_mutex_destroy(&p->mu);
    free(p);
}

/* A thread for every core but this one (none if threads can't start). */
static struct pool *pool_new(void) {
    struct pool *p = calloc(1, sizeof *p);
    if (!p)
        return NULL;
    pthread_mutex_init(&p->mu, NULL);
    pthread_cond_init(&p->go, NULL);
    pthread_cond_init(&p->done, NULL);
    long cores = sysconf(_SC_NPROCESSORS_ONLN);
    int n = cores < 1 ? 1 : cores > MAX_THREADS ? MAX_THREADS : (int)cores;
    for (int i = 0; i < n - 1; i++) {
        struct worker *w = malloc(sizeof *w);
        if (!w)
            break;
        *w = (struct worker){p, i};
        if (pthread_create(&p->th[i], NULL, work, w) != 0) {
            free(w);
            break;
        }
        p->workers++;
    }
    return p;
}

void tone_apply(struct tone_map *m, const uint16_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h) {
    if (!m->pool)
        m->pool = pool_new();
    struct pool *p = m->pool;
    int workers = p ? p->workers : 0;
    /* Slices of at least 16 rows: one per worker and one here. */
    int n = workers + 1;
    if (n > h / 16)
        n = h / 16 > 0 ? h / 16 : 1;
    struct job mine = {m, src, src_stride, dst, dst_stride, w, h * (n - 1) / n, h};
    if (n > 1) {
        pthread_mutex_lock(&p->mu);
        for (int i = 0; i < workers; i++) {
            /* Workers past the slices get none. */
            int k = i < n - 1 ? i : n - 1;
            int y0 = i < n - 1 ? h * k / n : 0, y1 = i < n - 1 ? h * (k + 1) / n : 0;
            p->jobs[i] = (struct job){m, src, src_stride, dst, dst_stride, w, y0, y1};
        }
        p->left = workers;
        p->round++;
        pthread_cond_broadcast(&p->go);
        pthread_mutex_unlock(&p->mu);
    }
    rows(&mine);
    if (n > 1) {
        pthread_mutex_lock(&p->mu);
        while (p->left > 0)
            pthread_cond_wait(&p->done, &p->mu);
        pthread_mutex_unlock(&p->mu);
    }
}

static double hlg_from_scene(double e) {
    const double a = 0.17883277, b = 0.28466892, c = 0.55991073;
    return e <= 1.0 / 12 ? sqrt(3 * fmax(e, 0)) : a * log(12 * e - b) + c;
}

void tone_sdr_in_hdr(int transfer, double white, uint8_t r, uint8_t g, uint8_t b, uint16_t out[3]) {
    double lr = pow(r / 255.0, 2.4), lg = pow(g / 255.0, 2.4), lb = pow(b / 255.0, 2.4);
    /* BT.709 to BT.2020 (BT.2087). */
    double c[3] = {0.6274 * lr + 0.3293 * lg + 0.0433 * lb, 0.0691 * lr + 0.9195 * lg + 0.0114 * lb,
                   0.0164 * lr + 0.0880 * lg + 0.8956 * lb};
    for (int i = 0; i < 3; i++) {
        /* HLG scene light 0.2647 encodes to 75%: the reference white. */
        double v = transfer == TONE_HLG ? hlg_from_scene(c[i] * 0.2647 * white / TONE_SDR_WHITE)
                                        : nits_to_pq(c[i] * white);
        v = v * 1023 + 0.5;
        out[i] = (uint16_t)(v > 1023 ? 1023 : v < 0 ? 0 : v);
    }
}
