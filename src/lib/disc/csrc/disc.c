/* See disc.h. */
#include "disc.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <dvdread/dvd_reader.h>
#include <dvdread/ifo_read.h>
#include <dvdread/ifo_types.h>
#include <libbluray/bluray.h>
#include <libbluray/filesystem.h>
#include <libbluray/log_control.h>

struct title_data {
    struct tdisc_title t;
    int64_t *chapters;
    struct tdisc_stream *streams;
    uint32_t palette[16];
};

struct tdisc {
    struct tdisc_info info;
    struct title_data *titles;
};

static void set_err(char *err, int errlen, const char *fmt, ...) {
    if (!err || errlen <= 0)
        return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, errlen, fmt, ap);
    va_end(ap);
}

static void quiet_bluray(void) {
    /* libbluray reports every file it looks for on stderr otherwise. */
    bd_set_debug_mask(DBG_CRIT);
}

/* ------------------------------------------------------------------ DVD -- */

#define DVD_BLOCK DVD_VIDEO_LB_LEN

/* BCD time, the two high bits of the frame byte the rate (1: 25, 3: 30). */
static int64_t dvd_time_ms(const dvd_time_t *t) {
#define BCD(x) ((((x) >> 4) & 0xf) * 10 + ((x) & 0xf))
    int64_t ms = ((int64_t)BCD(t->hour) * 3600 + BCD(t->minute) * 60 + BCD(t->second)) * 1000;
    int frames = BCD(t->frame_u & 0x3f);
    int rate = (t->frame_u >> 6) == 1 ? 25 : 30;
    ms += frames * 1000 / rate;
#undef BCD
    return ms;
}

/* The cells a title plays through: in an angle block, the first angle's. */
static int cell_used(const cell_playback_t *c) {
    return c->block_type != BLOCK_TYPE_ANGLE_BLOCK || c->block_mode == BLOCK_MODE_FIRST_CELL;
}

/* 0x00YYCrCb (ITU-R BT.601, limited range) to 0xRRGGBB. */
static uint32_t ycrcb_to_rgb(uint32_t v) {
    double y = 1.164 * ((int)((v >> 16) & 0xff) - 16);
    double cr = (int)((v >> 8) & 0xff) - 128;
    double cb = (int)(v & 0xff) - 128;
    double c[3] = {y + 1.596 * cr, y - 0.813 * cr - 0.391 * cb, y + 2.018 * cb};
    uint32_t out = 0;
    for (int i = 0; i < 3; i++) {
        int x = (int)(c[i] + 0.5);
        x = x < 0 ? 0 : x > 255 ? 255 : x;
        out = (out << 8) | (uint32_t)x;
    }
    return out;
}

static void lang2(char out[4], uint16_t code) {
    out[0] = (char)(code >> 8);
    out[1] = (char)(code & 0xff);
    out[2] = 0;
    if (out[0] < 'a' || out[0] > 'z' || out[1] < 'a' || out[1] > 'z')
        out[0] = 0;
}

/* The title's program chain: its first part's. Titles of several program
 * chains (rare outside menus) play their first one. */
static pgc_t *dvd_title_pgc(ifo_handle_t *vts, int vts_ttn, int *pgcn_out) {
    if (!vts || !vts->vts_ptt_srpt || !vts->vts_pgcit || vts_ttn < 1 || vts_ttn > vts->vts_ptt_srpt->nr_of_srpts)
        return NULL;
    ttu_t *ttu = &vts->vts_ptt_srpt->title[vts_ttn - 1];
    if (ttu->nr_of_ptts < 1)
        return NULL;
    int pgcn = ttu->ptt[0].pgcn;
    if (pgcn < 1 || pgcn > vts->vts_pgcit->nr_of_pgci_srp)
        return NULL;
    if (pgcn_out)
        *pgcn_out = pgcn;
    return vts->vts_pgcit->pgci_srp[pgcn - 1].pgc;
}

static void dvd_streams(struct title_data *td, ifo_handle_t *vts, pgc_t *pgc) {
    vtsi_mat_t *m = vts->vtsi_mat;
    int na = m->nr_of_vts_audio_streams > 8 ? 8 : m->nr_of_vts_audio_streams;
    int ns = m->nr_of_vts_subp_streams > 32 ? 32 : m->nr_of_vts_subp_streams;
    td->streams = calloc(na + ns + 1, sizeof *td->streams);
    if (!td->streams)
        return;
    int n = 0;
    for (int i = 0; i < na; i++) {
        uint16_t ctl = pgc->audio_control[i];
        if (!(ctl & 0x8000))
            continue;
        int phys = (ctl >> 8) & 7;
        audio_attr_t *a = &m->vts_audio_attr[i];
        struct tdisc_stream *s = &td->streams[n];
        s->type = TDISC_AUDIO;
        s->channels = a->channels + 1;
        lang2(s->lang, a->lang_code);
        switch (a->audio_format) {
        case 0: s->id = 0x80 + phys; snprintf(s->codec, sizeof s->codec, "ac3"); break;
        case 2:
        case 3: s->id = 0x1c0 + phys; snprintf(s->codec, sizeof s->codec, "mp2"); break;
        case 4: s->id = 0xa0 + phys; snprintf(s->codec, sizeof s->codec, "pcm_dvd"); break;
        case 6: s->id = 0x88 + phys; snprintf(s->codec, sizeof s->codec, "dts"); break;
        default: continue;
        }
        n++;
    }
    /* Which of a subpicture's streams shows depends on the picture's
     * shape: 16:9 (display_aspect_ratio 3) has its own. */
    int wide = m->vts_video_attr.display_aspect_ratio == 3;
    for (int i = 0; i < ns; i++) {
        uint32_t ctl = pgc->subp_control[i];
        if (!(ctl & 0x80000000u))
            continue;
        int phys = wide ? (ctl >> 16) & 0x1f : (ctl >> 24) & 0x1f;
        struct tdisc_stream *s = &td->streams[n++];
        s->type = TDISC_SUBTITLE;
        s->id = 0x20 + phys;
        lang2(s->lang, m->vts_subp_attr[i].lang_code);
        snprintf(s->codec, sizeof s->codec, "dvd_subtitle");
    }
    td->t.streams = n;
}

static void dvd_chapters(struct title_data *td, ifo_handle_t *vts, int vts_ttn, int pgcn, pgc_t *pgc) {
    ttu_t *ttu = &vts->vts_ptt_srpt->title[vts_ttn - 1];
    td->chapters = calloc(ttu->nr_of_ptts + 1, sizeof *td->chapters);
    if (!td->chapters || !pgc->cell_playback || !pgc->program_map)
        return;
    int n = 0;
    for (int k = 0; k < ttu->nr_of_ptts; k++) {
        if (ttu->ptt[k].pgcn != pgcn)
            break;
        int pgn = ttu->ptt[k].pgn;
        if (pgn < 1 || pgn > pgc->nr_of_programs)
            continue;
        int cell = pgc->program_map[pgn - 1]; /* 1-based */
        int64_t at = 0;
        for (int c = 0; c < cell - 1 && c < pgc->nr_of_cells; c++)
            if (cell_used(&pgc->cell_playback[c]))
                at += dvd_time_ms(&pgc->cell_playback[c].playback_time);
        td->chapters[n++] = at;
    }
    td->t.chapters = n;
}

/* Whether a title's first sectors are scrambled (CSS): the PES headers say
 * so. Unscrambled once libdvdcss is there and has the keys. */
static int dvd_scrambled(dvd_reader_t *dvd, int vtsn, pgc_t *pgc) {
    if (!pgc || pgc->nr_of_cells < 1 || !pgc->cell_playback)
        return 0;
    dvd_file_t *f = DVDOpenFile(dvd, vtsn, DVD_READ_TITLE_VOBS);
    if (!f)
        return 0;
    unsigned char *buf = NULL;
    int scrambled = 0;
    if (posix_memalign((void **)&buf, DVD_BLOCK, 16 * DVD_BLOCK) == 0) {
        uint32_t first = pgc->cell_playback[0].first_sector;
        ssize_t n = DVDReadBlocks(f, (int)first, 16, buf);
        for (ssize_t b = 0; b < n && !scrambled; b++) {
            unsigned char *p = buf + b * DVD_BLOCK;
            /* A pack header (14 bytes, MPEG-2), then the first PES packet. */
            if (p[0] || p[1] || p[2] != 1 || p[3] != 0xba)
                continue;
            unsigned char *pes = p + 14 + (p[13] & 7);
            if (pes[0] || pes[1] || pes[2] != 1)
                continue;
            int sid = pes[3];
            /* Video and private stream 1 (AC-3, DTS, subpictures). */
            if ((sid == 0xe0 || sid == 0xbd) && (pes[6] & 0x30))
                scrambled = 1;
        }
    }
    free(buf);
    DVDCloseFile(f);
    return scrambled;
}

static tdisc *dvd_open(const char *root, char *err, int errlen) {
    dvd_reader_t *dvd = DVDOpen(root);
    if (!dvd) {
        set_err(err, errlen, "this DVD can't be read");
        return NULL;
    }
    ifo_handle_t *vmg = ifoOpen(dvd, 0);
    if (!vmg || !vmg->tt_srpt) {
        if (vmg)
            ifoClose(vmg);
        DVDClose(dvd);
        set_err(err, errlen, "this DVD's title list can't be read");
        return NULL;
    }
    tdisc *d = calloc(1, sizeof *d);
    int count = vmg->tt_srpt->nr_of_srpts;
    d->titles = calloc(count + 1, sizeof *d->titles);
    if (!d || !d->titles) {
        free(d);
        ifoClose(vmg);
        DVDClose(dvd);
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    ifo_handle_t *vts_cache[100] = {0};
    int64_t longest = -1;
    d->info.main_title = -1;
    int n = 0;
    for (int i = 0; i < count; i++) {
        title_info_t *ti = &vmg->tt_srpt->title[i];
        int vtsn = ti->title_set_nr;
        if (vtsn < 1 || vtsn > 99)
            continue;
        if (!vts_cache[vtsn])
            vts_cache[vtsn] = ifoOpen(dvd, vtsn);
        ifo_handle_t *vts = vts_cache[vtsn];
        int pgcn = 0;
        pgc_t *pgc = dvd_title_pgc(vts, ti->vts_ttn, &pgcn);
        if (!pgc || !vts->vtsi_mat)
            continue;
        struct title_data *td = &d->titles[n];
        td->t.id = i + 1;
        td->t.duration_ms = dvd_time_ms(&pgc->playback_time);
        td->t.angles = ti->nr_of_angles ? ti->nr_of_angles : 1;
        dvd_chapters(td, vts, ti->vts_ttn, pgcn, pgc);
        dvd_streams(td, vts, pgc);
        for (int c = 0; c < 16; c++)
            td->palette[c] = ycrcb_to_rgb(pgc->palette[c]);
        td->t.has_palette = 1;
        if (td->t.duration_ms > longest) {
            longest = td->t.duration_ms;
            d->info.main_title = n;
        }
        n++;
    }
    d->info.title_count = n;
    if (d->info.main_title >= 0) {
        title_info_t *ti = &vmg->tt_srpt->title[d->titles[d->info.main_title].t.id - 1];
        pgc_t *pgc = dvd_title_pgc(vts_cache[ti->title_set_nr], ti->vts_ttn, NULL);
        d->info.encrypted = dvd_scrambled(dvd, ti->title_set_nr, pgc);
    }
    for (int v = 0; v < 100; v++)
        if (vts_cache[v])
            ifoClose(vts_cache[v]);
    ifoClose(vmg);
    DVDClose(dvd);
    return d;
}

/* -------------------------------------------------------------- Blu-ray -- */

static const char *bd_codec(int coding_type) {
    switch (coding_type) {
    case 0x80: return "pcm_bluray";
    case 0x81: return "ac3";
    case 0x82: return "dts";
    case 0x83: return "truehd";
    case 0x84:
    case 0xa1: return "eac3";
    case 0x85: return "dts-hd hra";
    case 0x86: return "dts-hd ma";
    case 0xa2: return "dts-hd";
    case 0x90: return "pgs";
    case 0x92: return "text";
    default: return "";
    }
}

static int bd_channels(int format) {
    switch (format) {
    case 1: return 1;  /* mono */
    case 3: return 2;  /* stereo */
    case 6: return 6;  /* multichannel */
    case 12: return 6; /* stereo and multichannel */
    default: return 0;
    }
}

static void bd_lang(char out[4], const uint8_t lang[4]) {
    memcpy(out, lang, 3);
    out[3] = 0;
    for (int i = 0; i < 3; i++)
        if (out[i] < 'a' || out[i] > 'z')
            out[0] = 0;
}

static void bd_fill(struct title_data *td, const BLURAY_TITLE_INFO *ti) {
    td->t.id = (int)ti->playlist;
    td->t.duration_ms = (int64_t)(ti->duration / 90);
    td->t.angles = ti->angle_count ? ti->angle_count : 1;
    td->chapters = calloc(ti->chapter_count + 1, sizeof *td->chapters);
    if (td->chapters) {
        for (uint32_t k = 0; k < ti->chapter_count; k++)
            td->chapters[k] = (int64_t)(ti->chapters[k].start / 90);
        td->t.chapters = (int)ti->chapter_count;
    }
    if (ti->clip_count < 1)
        return;
    /* Every clip of a playlist has the same streams: its first says. */
    const BLURAY_CLIP_INFO *c = &ti->clips[0];
    td->streams = calloc(c->audio_stream_count + c->pg_stream_count + 1, sizeof *td->streams);
    if (!td->streams)
        return;
    int n = 0;
    for (int i = 0; i < c->audio_stream_count; i++) {
        const BLURAY_STREAM_INFO *si = &c->audio_streams[i];
        struct tdisc_stream *s = &td->streams[n++];
        s->type = TDISC_AUDIO;
        s->id = si->pid;
        s->channels = bd_channels(si->format);
        bd_lang(s->lang, si->lang);
        snprintf(s->codec, sizeof s->codec, "%s", bd_codec(si->coding_type));
    }
    for (int i = 0; i < c->pg_stream_count; i++) {
        const BLURAY_STREAM_INFO *si = &c->pg_streams[i];
        struct tdisc_stream *s = &td->streams[n++];
        s->type = TDISC_SUBTITLE;
        s->id = si->pid;
        bd_lang(s->lang, si->lang);
        snprintf(s->codec, sizeof s->codec, "%s", bd_codec(si->coding_type));
    }
    td->t.streams = n;
}

static tdisc *bluray_open(const char *root, char *err, int errlen) {
    quiet_bluray();
    BLURAY *bd = bd_open(root, NULL);
    if (!bd) {
        set_err(err, errlen, "this Blu-ray can't be read");
        return NULL;
    }
    tdisc *d = calloc(1, sizeof *d);
    if (!d) {
        bd_close(bd);
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    const BLURAY_DISC_INFO *di = bd_get_disc_info(bd);
    if (di) {
        d->info.encrypted = (di->aacs_detected && !di->aacs_handled) || (di->bdplus_detected && !di->bdplus_handled);
        if (di->disc_name)
            snprintf(d->info.name, sizeof d->info.name, "%s", di->disc_name);
    }
    d->info.main_title = -1;
    /* Relevant: without the same playlist twice, nor one that only repeats
     * a clip. */
    uint32_t count = bd_get_titles(bd, TITLES_RELEVANT, 0);
    d->titles = calloc(count + 1, sizeof *d->titles);
    if (!d->titles) {
        bd_close(bd);
        free(d);
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    int main = bd_get_main_title(bd);
    int n = 0;
    for (uint32_t i = 0; i < count; i++) {
        BLURAY_TITLE_INFO *ti = bd_get_title_info(bd, i, 0);
        if (!ti)
            continue;
        bd_fill(&d->titles[n], ti);
        if ((int)i == main)
            d->info.main_title = n;
        bd_free_title_info(ti);
        n++;
    }
    d->info.title_count = n;
    bd_close(bd);
    return d;
}

/* --------------------------------------------------------------- titles -- */

tdisc *tdisc_open(const char *root, int kind, char *err, int errlen) {
    if (kind == TDISC_DVD)
        return dvd_open(root, err, errlen);
    if (kind == TDISC_BLURAY)
        return bluray_open(root, err, errlen);
    set_err(err, errlen, "not a disc kind");
    return NULL;
}

void tdisc_close(tdisc *d) {
    if (!d)
        return;
    for (int i = 0; i < d->info.title_count; i++) {
        free(d->titles[i].chapters);
        free(d->titles[i].streams);
    }
    free(d->titles);
    free(d);
}

void tdisc_info(tdisc *d, struct tdisc_info *out) {
    *out = d->info;
}

int tdisc_title(tdisc *d, int index, struct tdisc_title *out) {
    if (index < 0 || index >= d->info.title_count)
        return -1;
    *out = d->titles[index].t;
    return 0;
}

int tdisc_title_chapters(tdisc *d, int index, int64_t *out, int max) {
    if (index < 0 || index >= d->info.title_count)
        return -1;
    struct title_data *td = &d->titles[index];
    int n = td->t.chapters < max ? td->t.chapters : max;
    if (n > 0)
        memcpy(out, td->chapters, n * sizeof *out);
    return n;
}

int tdisc_title_streams(tdisc *d, int index, struct tdisc_stream *out, int max) {
    if (index < 0 || index >= d->info.title_count)
        return -1;
    struct title_data *td = &d->titles[index];
    int n = td->t.streams < max ? td->t.streams : max;
    if (n > 0)
        memcpy(out, td->streams, n * sizeof *out);
    return n;
}

int tdisc_title_palette(tdisc *d, int index, uint32_t out[16]) {
    if (index < 0 || index >= d->info.title_count || !d->titles[index].t.has_palette)
        return -1;
    memcpy(out, d->titles[index].palette, sizeof d->titles[index].palette);
    return 0;
}

/* --------------------------------------------------------------- reader -- */

/* A title is a list of extents, read one after the other: a DVD's cells
 * (sectors of its title set's VOBs), a Blu-ray's clips (.m2ts files). */
struct extent {
    int64_t start; /* in the title's stream */
    int64_t size;
    uint32_t first_sector; /* DVD */
    char clip[6];          /* Blu-ray */
};

#define DVD_CACHE_BLOCKS 64

struct tdisc_reader {
    int kind;
    struct extent *ext;
    int next;
    int64_t size, pos;
    /* DVD */
    dvd_reader_t *dvd;
    dvd_file_t *vobs;
    unsigned char *cache;
    int64_t cache_pos; /* stream position of cache[0] */
    int cache_len;
    /* Blu-ray */
    BLURAY *bd;
    BD_FILE_H *file;
    int file_ext; /* the extent `file` is, -1 none */
};

static int find_extent(tdisc_reader *r, int64_t pos) {
    for (int i = 0; i < r->next; i++)
        if (pos < r->ext[i].start + r->ext[i].size)
            return i;
    return -1;
}

static int dvd_reader_init(tdisc_reader *r, const char *root, int id, char *err, int errlen) {
    r->dvd = DVDOpen(root);
    if (!r->dvd) {
        set_err(err, errlen, "this DVD can't be read");
        return -1;
    }
    ifo_handle_t *vmg = ifoOpen(r->dvd, 0);
    if (!vmg || !vmg->tt_srpt || id < 1 || id > vmg->tt_srpt->nr_of_srpts) {
        if (vmg)
            ifoClose(vmg);
        set_err(err, errlen, "this DVD has no title %d", id);
        return -1;
    }
    title_info_t *ti = &vmg->tt_srpt->title[id - 1];
    int vtsn = ti->title_set_nr, ttn = ti->vts_ttn;
    ifoClose(vmg);
    ifo_handle_t *vts = ifoOpen(r->dvd, vtsn);
    pgc_t *pgc = dvd_title_pgc(vts, ttn, NULL);
    if (!pgc || !pgc->cell_playback || pgc->nr_of_cells < 1) {
        if (vts)
            ifoClose(vts);
        set_err(err, errlen, "title %d of this DVD can't be read", id);
        return -1;
    }
    r->ext = calloc(pgc->nr_of_cells, sizeof *r->ext);
    for (int c = 0; r->ext && c < pgc->nr_of_cells; c++) {
        cell_playback_t *cp = &pgc->cell_playback[c];
        if (!cell_used(cp) || cp->last_sector < cp->first_sector)
            continue;
        struct extent *e = &r->ext[r->next++];
        e->start = r->size;
        e->size = (int64_t)(cp->last_sector - cp->first_sector + 1) * DVD_BLOCK;
        e->first_sector = cp->first_sector;
        r->size += e->size;
    }
    ifoClose(vts);
    r->vobs = DVDOpenFile(r->dvd, vtsn, DVD_READ_TITLE_VOBS);
    if (!r->ext || !r->vobs || posix_memalign((void **)&r->cache, DVD_BLOCK, DVD_CACHE_BLOCKS * DVD_BLOCK)) {
        r->cache = NULL;
        set_err(err, errlen, "title %d of this DVD can't be read", id);
        return -1;
    }
    return 0;
}

static int dvd_reader_read(tdisc_reader *r, uint8_t *buf, int len) {
    if (r->pos < r->cache_pos || r->pos >= r->cache_pos + r->cache_len) {
        /* Fill the cache from the block `pos` is in, to the end of its
         * extent at most. */
        int i = find_extent(r, r->pos);
        if (i < 0)
            return 0;
        struct extent *e = &r->ext[i];
        int64_t block = (r->pos - e->start) / DVD_BLOCK;
        int64_t left = e->size / DVD_BLOCK - block;
        int count = left < DVD_CACHE_BLOCKS ? (int)left : DVD_CACHE_BLOCKS;
        ssize_t got = DVDReadBlocks(r->vobs, (int)(e->first_sector + block), count, r->cache);
        if (got <= 0)
            return -1;
        r->cache_pos = e->start + block * DVD_BLOCK;
        r->cache_len = (int)got * DVD_BLOCK;
    }
    int64_t off = r->pos - r->cache_pos;
    int n = (int)(r->cache_len - off);
    if (n > len)
        n = len;
    memcpy(buf, r->cache + off, n);
    r->pos += n;
    return n;
}

static int bluray_reader_init(tdisc_reader *r, const char *root, int id, char *err, int errlen) {
    quiet_bluray();
    r->file_ext = -1;
    r->bd = bd_open(root, NULL);
    if (!r->bd) {
        set_err(err, errlen, "this Blu-ray can't be read");
        return -1;
    }
    BLURAY_TITLE_INFO *ti = bd_get_playlist_info(r->bd, (uint32_t)id, 0);
    if (!ti || ti->clip_count < 1) {
        if (ti)
            bd_free_title_info(ti);
        set_err(err, errlen, "this Blu-ray has no playlist %05d", id);
        return -1;
    }
    r->ext = calloc(ti->clip_count, sizeof *r->ext);
    for (uint32_t i = 0; r->ext && i < ti->clip_count; i++) {
        struct extent *e = &r->ext[r->next];
        memcpy(e->clip, ti->clips[i].clip_id, 5);
        e->clip[5] = 0;
        char path[64];
        snprintf(path, sizeof path, "BDMV/STREAM/%s.m2ts", e->clip);
        BD_FILE_H *f = bd_open_file_dec(r->bd, path);
        if (!f)
            continue;
        int64_t size = f->seek(f, 0, SEEK_END);
        f->close(f);
        if (size <= 0)
            continue;
        e->start = r->size;
        e->size = size;
        r->size += size;
        r->next++;
    }
    bd_free_title_info(ti);
    if (!r->ext || r->next == 0) {
        set_err(err, errlen, "playlist %05d of this Blu-ray can't be read", id);
        return -1;
    }
    return 0;
}

static int bluray_reader_read(tdisc_reader *r, uint8_t *buf, int len) {
    int i = find_extent(r, r->pos);
    if (i < 0)
        return 0;
    struct extent *e = &r->ext[i];
    if (r->file_ext != i) {
        if (r->file)
            r->file->close(r->file);
        char path[64];
        snprintf(path, sizeof path, "BDMV/STREAM/%s.m2ts", e->clip);
        r->file = bd_open_file_dec(r->bd, path);
        r->file_ext = r->file ? i : -1;
        if (!r->file)
            return -1;
    }
    int64_t off = r->pos - e->start;
    if (r->file->tell(r->file) != off && r->file->seek(r->file, off, SEEK_SET) != off)
        return -1;
    int64_t want = e->size - off < len ? e->size - off : len;
    int64_t got = r->file->read(r->file, buf, want);
    if (got < 0)
        return -1;
    if (got == 0) {
        /* Shorter than it said: on to the next clip. */
        r->pos = e->start + e->size;
        return i + 1 < r->next ? bluray_reader_read(r, buf, len) : 0;
    }
    r->pos += got;
    return (int)got;
}

tdisc_reader *tdisc_reader_open(const char *root, int kind, int id, char *err, int errlen) {
    tdisc_reader *r = calloc(1, sizeof *r);
    if (!r) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    r->kind = kind;
    int ok = kind == TDISC_DVD      ? dvd_reader_init(r, root, id, err, errlen)
           : kind == TDISC_BLURAY ? bluray_reader_init(r, root, id, err, errlen)
                                  : -1;
    if (ok < 0) {
        tdisc_reader_close(r);
        return NULL;
    }
    return r;
}

void tdisc_reader_close(tdisc_reader *r) {
    if (!r)
        return;
    if (r->vobs)
        DVDCloseFile(r->vobs);
    if (r->dvd)
        DVDClose(r->dvd);
    free(r->cache);
    if (r->file)
        r->file->close(r->file);
    if (r->bd)
        bd_close(r->bd);
    free(r->ext);
    free(r);
}

int tdisc_reader_read(tdisc_reader *r, uint8_t *buf, int len) {
    if (len <= 0 || r->pos >= r->size)
        return 0;
    return r->kind == TDISC_DVD ? dvd_reader_read(r, buf, len) : bluray_reader_read(r, buf, len);
}

int tdisc_reader_seek(tdisc_reader *r, int64_t pos) {
    if (pos < 0 || pos > r->size)
        return -1;
    r->pos = pos;
    return 0;
}

int64_t tdisc_reader_size(tdisc_reader *r) {
    return r->size;
}
