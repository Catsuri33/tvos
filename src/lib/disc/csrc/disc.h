/* Discs: DVD-Video (libdvdread) and Blu-ray (libbluray), read from the
 * folder their filesystem is mounted on. Only what the player needs: the
 * titles (length, chapters, tracks) and a title's bytes as one stream
 * (MPEG-PS for a DVD, M2TS for a Blu-ray).
 *
 * Copy protection is the libraries' business: libdvdread loads libdvdcss,
 * and libbluray libaacs and libbdplus, at run time when they are there.
 * Nothing here changes when they are. */
#ifndef TDISC_H
#define TDISC_H

#include <stdint.h>

#define TDISC_DVD 1
#define TDISC_BLURAY 2

#define TDISC_AUDIO 1
#define TDISC_SUBTITLE 2

typedef struct tdisc tdisc;
typedef struct tdisc_reader tdisc_reader;

struct tdisc_info {
    /* 1: copy protected, and the library that would undo it isn't there
     * (or can't). */
    int encrypted;
    int title_count;
    /* The title a viewer most likely wants (the film): an index into the
     * titles, -1 if none. */
    int main_title;
    char name[256]; /* the disc's own name for itself, if it has one */
};

struct tdisc_title {
    /* DVD: the title number (1..99). Blu-ray: the playlist (00800.mpls:
     * 800). What tdisc_reader_open takes. */
    int id;
    int64_t duration_ms;
    int chapters;
    int angles;
    int streams;
    int has_palette;
};

struct tdisc_stream {
    /* What FFmpeg calls it (AVStream.id): a Blu-ray's PID, a DVD's
     * sub-stream (0x80 the first AC-3 track, 0x20 the first subpicture). */
    int id;
    int type; /* TDISC_AUDIO, TDISC_SUBTITLE */
    char lang[4];
    char codec[16];
    int channels;
};

/* `root`: where the disc is mounted. */
tdisc *tdisc_open(const char *root, int kind, char *err, int errlen);
void tdisc_close(tdisc *d);
void tdisc_info(tdisc *d, struct tdisc_info *out);
int tdisc_title(tdisc *d, int index, struct tdisc_title *out);
/* Start of each chapter, in ms from the title's start. Returns how many. */
int tdisc_title_chapters(tdisc *d, int index, int64_t *out, int max);
int tdisc_title_streams(tdisc *d, int index, struct tdisc_stream *out, int max);
/* A DVD's subpicture colours, as 0xRRGGBB. */
int tdisc_title_palette(tdisc *d, int index, uint32_t out[16]);

/* Title `id` (struct tdisc_title.id) as one stream of bytes. */
tdisc_reader *tdisc_reader_open(const char *root, int kind, int id, char *err, int errlen);
void tdisc_reader_close(tdisc_reader *r);
/* Bytes read, 0 at the end, <0 on failure. */
int tdisc_reader_read(tdisc_reader *r, uint8_t *buf, int len);
/* Go to `pos` (from the start). Returns 0, or <0 past the end. */
int tdisc_reader_seek(tdisc_reader *r, int64_t pos);
int64_t tdisc_reader_size(tdisc_reader *r);

#endif
