// vtp.h - shared helpers for the VTDecompressionSession probes.
// A ".vts" file is our own trivial container: one elementary stream as produced by
// VTCompressionSession (length-prefixed NAL units for H.264/HEVC), or parsed from IVF.
//
//   magic "VTS1" | codec fourcc u32 | width i32 | height i32 | timescale i32 | nsamples u32
//   | config_len u32 | config bytes (avcC / hvcC / vpcC / av1C payload, no box header)
//   | per sample: pts i64 | dts i64 | dur i64 | flags u32 | size u32 | bytes
//   flags: 1 = sync sample, 2 = droppable (nothing depends on it)
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurface.h>
#import <pthread.h>
#import <mach/mach_time.h>
#import <sys/resource.h>
#import <sys/time.h>

typedef struct {
    int64_t pts, dts, dur;
    uint32_t flags, size;
    uint8_t *data;
} VTPSample;

typedef struct {
    uint32_t codec;
    int32_t width, height, timescale;
    uint32_t nsamples;
    NSData *config;
    VTPSample *samples;
} VTPStream;

static inline double vtp_now(void) {
    static mach_timebase_info_data_t tb;
    if (tb.denom == 0) mach_timebase_info(&tb);
    return (double)mach_absolute_time() * tb.numer / tb.denom / 1e9;
}

static inline double vtp_cpu(void) { // user + system seconds of this process
    struct rusage ru;
    getrusage(RUSAGE_SELF, &ru);
    return ru.ru_utime.tv_sec + ru.ru_utime.tv_usec / 1e6 + ru.ru_stime.tv_sec + ru.ru_stime.tv_usec / 1e6;
}

static inline const char *vtp_4cc(uint32_t c) {
    static __thread char buf[8][8];
    static __thread int slot;
    char *b = buf[slot++ & 7];
    b[0] = (char)(c >> 24); b[1] = (char)(c >> 16); b[2] = (char)(c >> 8); b[3] = (char)c; b[4] = 0;
    for (int i = 0; i < 4; i++) if (b[i] < 32 || b[i] > 126) { snprintf(b, 8, "%u", c); break; }
    return b;
}

static inline uint32_t vtp_fourcc(const char *s) {
    return ((uint32_t)(uint8_t)s[0] << 24) | ((uint32_t)(uint8_t)s[1] << 16) | ((uint32_t)(uint8_t)s[2] << 8) | (uint8_t)s[3];
}

static inline uint64_t vtp_tid(void) {
    uint64_t t = 0;
    pthread_threadid_np(NULL, &t);
    return t;
}

static inline const char *vtp_tname(void) {
    static __thread char n[96];
    n[0] = 0;
    pthread_getname_np(pthread_self(), n, sizeof n);
    if (!n[0]) snprintf(n, sizeof n, "(unnamed)");
    return n;
}

static inline const char *vtp_qlabel(void) {
    const char *l = dispatch_queue_get_label(DISPATCH_CURRENT_QUEUE_LABEL);
    return l && l[0] ? l : "(none)";
}

static inline int vtp_save(const char *path, VTPStream *s) {
    FILE *f = fopen(path, "wb");
    if (!f) return -1;
    fwrite("VTS1", 1, 4, f);
    fwrite(&s->codec, 4, 1, f); fwrite(&s->width, 4, 1, f); fwrite(&s->height, 4, 1, f);
    fwrite(&s->timescale, 4, 1, f); fwrite(&s->nsamples, 4, 1, f);
    uint32_t cl = (uint32_t)s->config.length;
    fwrite(&cl, 4, 1, f); fwrite(s->config.bytes, 1, cl, f);
    for (uint32_t i = 0; i < s->nsamples; i++) {
        VTPSample *p = &s->samples[i];
        fwrite(&p->pts, 8, 1, f); fwrite(&p->dts, 8, 1, f); fwrite(&p->dur, 8, 1, f);
        fwrite(&p->flags, 4, 1, f); fwrite(&p->size, 4, 1, f); fwrite(p->data, 1, p->size, f);
    }
    fclose(f);
    return 0;
}

static inline VTPStream *vtp_load(const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) { fprintf(stderr, "cannot open %s\n", path); exit(2); }
    char magic[4];
    VTPStream *s = calloc(1, sizeof *s);
    uint32_t cl = 0;
    if (fread(magic, 1, 4, f) != 4 || memcmp(magic, "VTS1", 4)) { fprintf(stderr, "bad magic %s\n", path); exit(2); }
    fread(&s->codec, 4, 1, f); fread(&s->width, 4, 1, f); fread(&s->height, 4, 1, f);
    fread(&s->timescale, 4, 1, f); fread(&s->nsamples, 4, 1, f); fread(&cl, 4, 1, f);
    NSMutableData *cfg = [NSMutableData dataWithLength:cl];
    fread(cfg.mutableBytes, 1, cl, f);
    s->config = cfg;
    s->samples = calloc(s->nsamples ? s->nsamples : 1, sizeof(VTPSample));
    for (uint32_t i = 0; i < s->nsamples; i++) {
        VTPSample *p = &s->samples[i];
        fread(&p->pts, 8, 1, f); fread(&p->dts, 8, 1, f); fread(&p->dur, 8, 1, f);
        fread(&p->flags, 4, 1, f); fread(&p->size, 4, 1, f);
        p->data = malloc(p->size ? p->size : 1);
        fread(p->data, 1, p->size, f);
    }
    fclose(f);
    return s;
}

static inline NSString *vtp_atom_name(uint32_t codec) {
    switch (codec) {
        case 'avc1': return @"avcC";
        case 'hvc1': return @"hvcC";
        case 'vp09': return @"vpcC";
        case 'av01': return @"av1C";
        default: return @"esds";
    }
}

// Path A: generic. Raw codec configuration record passed through untouched.
static inline CMVideoFormatDescriptionRef vtp_fmt_atoms_cfg(uint32_t codec, int w, int h, NSData *config, NSDictionary *extra, OSStatus *st) {
    NSMutableDictionary *ext = [NSMutableDictionary dictionary];
    if (config) ext[(__bridge NSString *)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms] = @{vtp_atom_name(codec): config};
    if (extra) [ext addEntriesFromDictionary:extra];
    CMVideoFormatDescriptionRef fmt = NULL;
    OSStatus s = CMVideoFormatDescriptionCreate(NULL, codec, w, h, (__bridge CFDictionaryRef)ext, &fmt);
    if (st) *st = s;
    return fmt;
}

static inline CMVideoFormatDescriptionRef vtp_fmt_atoms(VTPStream *s, NSDictionary *extra) {
    OSStatus st = 0;
    CMVideoFormatDescriptionRef f = vtp_fmt_atoms_cfg(s->codec, s->width, s->height, s->config, extra, &st);
    if (st) fprintf(stderr, "CMVideoFormatDescriptionCreate: %d\n", (int)st);
    return f;
}

// Path B: parse avcC / hvcC ourselves and hand the parameter sets to CoreMedia.
static inline CMVideoFormatDescriptionRef vtp_fmt_paramsets(VTPStream *s, OSStatus *st, int *nsets) {
    const uint8_t *c = s->config.bytes;
    size_t n = s->config.length;
    const uint8_t *ps[64];
    size_t pl[64];
    int k = 0, nal = 4;
    CMVideoFormatDescriptionRef fmt = NULL;
    OSStatus r = -1;
    if (s->codec == 'avc1' && n > 6) {
        nal = (c[4] & 3) + 1;
        size_t o = 5;
        int nsps = c[o++] & 31;
        for (int i = 0; i < nsps && o + 2 <= n; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; ps[k] = c + o; pl[k++] = l; o += l; }
        int npps = o < n ? c[o++] : 0;
        for (int i = 0; i < npps && o + 2 <= n; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; ps[k] = c + o; pl[k++] = l; o += l; }
        r = CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, k, ps, pl, nal, &fmt);
    } else if (s->codec == 'hvc1' && n > 23) {
        nal = (c[21] & 3) + 1;
        int narr = c[22];
        size_t o = 23;
        for (int a = 0; a < narr && o + 3 <= n; a++) {
            o++; // array_completeness + NAL type
            int cnt = (c[o] << 8) | c[o + 1]; o += 2;
            for (int i = 0; i < cnt && o + 2 <= n && k < 64; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; ps[k] = c + o; pl[k++] = l; o += l; }
        }
        r = CMVideoFormatDescriptionCreateFromHEVCParameterSets(NULL, k, ps, pl, nal, NULL, &fmt);
    }
    if (st) *st = r;
    if (nsets) *nsets = k;
    return fmt;
}

// One access unit as a CMSampleBuffer. The block buffer references our memory (no copy).
static inline CMSampleBufferRef vtp_sample_raw(const uint8_t *data, size_t size, CMFormatDescriptionRef fmt, int64_t pts, int64_t dts, int64_t dur, int32_t ts) {
    CMBlockBufferRef bb = NULL;
    CMBlockBufferCreateWithMemoryBlock(NULL, (void *)data, size, kCFAllocatorNull, NULL, 0, size, 0, &bb);
    CMSampleTimingInfo ti = {CMTimeMake(dur, ts), CMTimeMake(pts, ts), CMTimeMake(dts, ts)};
    CMSampleBufferRef sb = NULL;
    size_t sz = size;
    CMSampleBufferCreateReady(NULL, bb, fmt, 1, 1, &ti, 1, &sz, &sb);
    if (bb) CFRelease(bb);
    return sb;
}

static inline CMSampleBufferRef vtp_sample(VTPStream *s, uint32_t i, CMFormatDescriptionRef fmt) {
    VTPSample *p = &s->samples[i];
    return vtp_sample_raw(p->data, p->size, fmt, p->pts, p->dts, p->dur, s->timescale);
}

static inline const char *vtp_cfstr(CFTypeRef v) {
    static __thread char buf[4][512];
    static __thread int slot;
    char *b = buf[slot++ & 3];
    if (!v) { snprintf(b, 512, "(null)"); return b; }
    NSString *d = [NSString stringWithFormat:@"%@", (__bridge id)v];
    d = [[d componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet] componentsJoinedByString:@" "];
    while ([d containsString:@"  "]) d = [d stringByReplacingOccurrencesOfString:@"  " withString:@" "];
    snprintf(b, 512, "%s", d.UTF8String);
    return b;
}
