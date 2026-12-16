// fmp4.h - minimal fragmented-MP4 reader shared by the audio-sync probes.
// Finds the first sample entry's codec box (esds / avcC), the media timescale,
// trex defaults, and every sample of every moof/trun (single track files only).
// Not a general parser: no 64-bit box sizes inside moov, no multiple tracks.
#ifndef FMP4_H
#define FMP4_H
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint64_t offset;   // absolute file offset of the sample bytes
    uint32_t size;
    uint32_t duration; // media timescale units
    int32_t cts;       // composition offset
    uint32_t flags;    // ISO sample flags (0x00010000 = non-sync)
    uint64_t dts;
} Fmp4Sample;

typedef struct {
    uint8_t *data;
    size_t len;
    uint32_t timescale;
    uint32_t trex_duration, trex_size, trex_flags;
    // codec configuration box payloads (pointers into data)
    const uint8_t *esds;  size_t esds_len;   // payload AFTER the 4-byte version/flags
    const uint8_t *esds_full; size_t esds_full_len; // payload INCLUDING version/flags
    const uint8_t *avcc;  size_t avcc_len;
    uint16_t width, height;      // visual sample entry
    uint16_t channels; uint32_t sample_rate; // audio sample entry
    int64_t elst_media_time; uint64_t elst_duration; int has_elst;
    Fmp4Sample *samples; size_t nsamples, cap;
} Fmp4;

static uint32_t rd32(const uint8_t *p) { return ((uint32_t)p[0] << 24) | (p[1] << 16) | (p[2] << 8) | p[3]; }
static uint16_t rd16(const uint8_t *p) { return (uint16_t)((p[0] << 8) | p[1]); }
static uint64_t rd64(const uint8_t *p) { return ((uint64_t)rd32(p) << 32) | rd32(p + 4); }

static void fmp4_push(Fmp4 *f, Fmp4Sample s) {
    if (f->nsamples == f->cap) {
        f->cap = f->cap ? f->cap * 2 : 256;
        f->samples = (Fmp4Sample *)realloc(f->samples, f->cap * sizeof(Fmp4Sample));
    }
    f->samples[f->nsamples++] = s;
}

typedef struct { uint64_t moof_off; uint64_t base; uint32_t def_dur, def_size, def_flags; uint64_t tfdt; } Fmp4Traf;

static void fmp4_walk(Fmp4 *f, size_t o, size_t e, Fmp4Traf *traf) {
    while (o + 8 <= e) {
        uint64_t sz = rd32(f->data + o); uint32_t t = rd32(f->data + o + 4); size_t hs = 8;
        if (sz == 1) { sz = rd64(f->data + o + 8); hs = 16; }
        if (sz == 0) sz = e - o;
        if (sz < hs || o + sz > e) return;
        const uint8_t *p = f->data + o + hs; size_t n = (size_t)sz - hs;
        switch (t) {
        case 'moov': case 'trak': case 'mdia': case 'minf': case 'stbl': case 'mvex': case 'edts':
            fmp4_walk(f, o + hs, o + sz, traf); break;
        case 'moof': { Fmp4Traf tr = {0}; tr.moof_off = o; tr.base = o;
            tr.def_dur = f->trex_duration; tr.def_size = f->trex_size; tr.def_flags = f->trex_flags;
            fmp4_walk(f, o + hs, o + sz, &tr); break; }
        case 'traf': fmp4_walk(f, o + hs, o + sz, traf); break;
        case 'mdhd': f->timescale = p[0] == 1 ? rd32(p + 20) : rd32(p + 12); break;
        case 'trex': f->trex_duration = rd32(p + 12); f->trex_size = rd32(p + 16); f->trex_flags = rd32(p + 20); break;
        case 'elst': { uint32_t cnt = rd32(p + 4); if (cnt >= 1) { f->has_elst = 1;
            if (p[0] == 1) { f->elst_duration = rd64(p + 8); f->elst_media_time = (int64_t)rd64(p + 16); }
            else { f->elst_duration = rd32(p + 8); f->elst_media_time = (int32_t)rd32(p + 12); } } break; }
        case 'stsd': fmp4_walk(f, o + hs + 8, o + sz, traf); break;
        case 'mp4a': case 'Opus': case 'fLaC':
            f->channels = rd16(p + 16); f->sample_rate = rd32(p + 24) >> 16;
            fmp4_walk(f, o + hs + 28, o + sz, traf); break;
        case 'avc1': case 'avc3': case 'hvc1': case 'hev1':
            f->width = rd16(p + 24); f->height = rd16(p + 26);
            fmp4_walk(f, o + hs + 78, o + sz, traf); break;
        case 'esds': f->esds_full = p; f->esds_full_len = n; f->esds = p + 4; f->esds_len = n - 4; break;
        case 'avcC': f->avcc = p; f->avcc_len = n; break;
        case 'tfhd': if (traf) { uint32_t fl = rd32(p) & 0xffffff; const uint8_t *q = p + 8;
            if (fl & 0x1) { traf->base = rd64(q); q += 8; }
            if (fl & 0x2) q += 4;
            if (fl & 0x8) { traf->def_dur = rd32(q); q += 4; }
            if (fl & 0x10) { traf->def_size = rd32(q); q += 4; }
            if (fl & 0x20) { traf->def_flags = rd32(q); q += 4; } } break;
        case 'tfdt': if (traf) traf->tfdt = p[0] == 1 ? rd64(p + 4) : rd32(p + 4); break;
        case 'trun': if (traf) { uint32_t fl = rd32(p) & 0xffffff; uint32_t cnt = rd32(p + 4); const uint8_t *q = p + 8;
            uint64_t off = traf->base; uint32_t first_flags = traf->def_flags; int has_first = 0;
            if (fl & 0x1) { off = traf->base + (int32_t)rd32(q); q += 4; }
            if (fl & 0x4) { first_flags = rd32(q); has_first = 1; q += 4; }
            for (uint32_t i = 0; i < cnt; i++) { Fmp4Sample s = {0};
                s.duration = traf->def_dur; s.size = traf->def_size; s.flags = traf->def_flags;
                if (fl & 0x100) { s.duration = rd32(q); q += 4; }
                if (fl & 0x200) { s.size = rd32(q); q += 4; }
                if (fl & 0x400) { s.flags = rd32(q); q += 4; }
                if (fl & 0x800) { s.cts = (int32_t)rd32(q); q += 4; }
                if (i == 0 && has_first) s.flags = first_flags;
                s.offset = off; off += s.size; s.dts = traf->tfdt; traf->tfdt += s.duration;
                fmp4_push(f, s); } } break;
        default: break;
        }
        o += (size_t)sz;
    }
}

static int fmp4_open(Fmp4 *f, const char *path) {
    memset(f, 0, sizeof *f);
    FILE *fp = fopen(path, "rb"); if (!fp) return -1;
    fseek(fp, 0, SEEK_END); f->len = (size_t)ftell(fp); fseek(fp, 0, SEEK_SET);
    f->data = (uint8_t *)malloc(f->len);
    if (fread(f->data, 1, f->len, fp) != f->len) { fclose(fp); return -1; }
    fclose(fp);
    fmp4_walk(f, 0, f->len, NULL);
    return 0;
}

// MPEG-4 descriptor walk: returns pointer/len of the DecoderSpecificInfo (tag 5) inside an
// ES_Descriptor (tag 3) -> DecoderConfigDescriptor (tag 4). Input: esds payload after version/flags.
static const uint8_t *esds_find_asc(const uint8_t *p, size_t n, size_t *out_len) {
    size_t i = 0;
    while (i < n) {
        uint8_t tag = p[i++]; size_t len = 0; int k = 0;
        while (i < n && k++ < 4) { uint8_t b = p[i++]; len = (len << 7) | (b & 0x7f); if (!(b & 0x80)) break; }
        if (tag == 3) { i += 3; continue; }      // ES_ID(2) + flags(1), then nested descriptors
        if (tag == 4) { i += 13; continue; }     // objectType, streamType, bufferSize(3), max, avg bitrate
        if (tag == 5) { *out_len = len; return p + i; }
        i += len;
    }
    return NULL;
}
#endif
