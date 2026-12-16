// p10_vp9_av1.m - VP9 and AV1 through VTDecompressionSession, using official conformance vectors
// (IVF or WebM/Matroska, parsed here). The file is untrusted data: every read is bounds-checked.
// usage: p10_vp9_av1 <file.ivf|.webm|.mkv> ...
#import "vtp.h"
#import <stdatomic.h>

// ---------- containers ----------
typedef struct { uint32_t codec; int w, h; NSMutableArray<NSData *> *frames; NSMutableArray<NSNumber *> *pts; } Clip;

static BOOL parse_ivf(NSData *d, Clip *c) {
    const uint8_t *p = d.bytes; size_t n = d.length;
    if (n < 32 || memcmp(p, "DKIF", 4)) return NO;
    c->codec = !memcmp(p + 8, "AV01", 4) ? 'av01' : !memcmp(p + 8, "VP90", 4) ? 'vp09' : 0;
    c->w = p[12] | (p[13] << 8); c->h = p[14] | (p[15] << 8);
    size_t o = p[6] | (p[7] << 8);
    while (o + 12 <= n) {
        uint32_t sz = p[o] | (p[o + 1] << 8) | (p[o + 2] << 16) | ((uint32_t)p[o + 3] << 24);
        uint64_t t = 0; memcpy(&t, p + o + 4, 8);
        o += 12;
        if (sz > n - o) break;
        [c->frames addObject:[d subdataWithRange:NSMakeRange(o, sz)]]; [c->pts addObject:@(t)];
        o += sz;
    }
    return c->codec != 0;
}

static uint64_t ebml_num(const uint8_t *p, size_t n, size_t *o, BOOL keepMarker, BOOL *unknown) {
    if (*o >= n) return 0;
    uint8_t b = p[*o]; int len = 1;
    while (len <= 8 && !(b & (0x80 >> (len - 1)))) len++;
    if (len > 8 || *o + len > n) { *o = n; return 0; }
    uint64_t v = keepMarker ? b : (b & (0xFF >> len));
    BOOL allOnes = (b & (0xFF >> len)) == (0xFF >> len);
    for (int i = 1; i < len; i++) { v = (v << 8) | p[*o + i]; if (p[*o + i] != 0xFF) allOnes = NO; }
    if (unknown) *unknown = allOnes;
    *o += len;
    return v;
}

static void parse_ebml(NSData *d, size_t o, size_t end, Clip *c, int64_t *clusterTime, int depth) {
    const uint8_t *p = d.bytes;
    while (o < end && depth < 8) {
        uint64_t id = ebml_num(p, end, &o, YES, NULL);
        BOOL unk = NO;
        uint64_t sz = ebml_num(p, end, &o, NO, &unk);
        if (unk || sz > end - o) sz = end - o;
        if (id == 0x18538067 || id == 0x1F43B675 || id == 0xA0 || id == 0x1654AE6B || id == 0xAE || id == 0xE0) parse_ebml(d, o, o + sz, c, clusterTime, depth + 1);
        else if (id == 0x86 && sz < 32) { char s[33] = {0}; memcpy(s, p + o, sz); c->codec = !strcmp(s, "V_VP9") ? 'vp09' : !strcmp(s, "V_AV1") ? 'av01' : c->codec; }
        else if (id == 0xB0 && sz <= 4) { int v = 0; for (uint64_t i = 0; i < sz; i++) v = (v << 8) | p[o + i]; c->w = v; }
        else if (id == 0xBA && sz <= 4) { int v = 0; for (uint64_t i = 0; i < sz; i++) v = (v << 8) | p[o + i]; c->h = v; }
        else if (id == 0xE7 && sz <= 8) { int64_t v = 0; for (uint64_t i = 0; i < sz; i++) v = (v << 8) | p[o + i]; *clusterTime = v; }
        else if ((id == 0xA3 || id == 0xA1) && sz > 4) {
            size_t q = o;
            ebml_num(p, o + sz, &q, NO, NULL); // track number
            if (q + 3 <= o + sz) { int16_t rel = (int16_t)((p[q] << 8) | p[q + 1]); q += 3; [c->frames addObject:[d subdataWithRange:NSMakeRange(q, o + sz - q)]]; [c->pts addObject:@(*clusterTime + rel)]; }
        }
        o += sz;
    }
}

// ---------- bit reader ----------
typedef struct { const uint8_t *p; size_t n, bit; } BR;
static uint32_t rb(BR *b, int bits) { uint32_t v = 0; for (int i = 0; i < bits; i++) { size_t byte = b->bit >> 3; uint32_t x = byte < b->n ? (b->p[byte] >> (7 - (b->bit & 7))) & 1 : 0; v = (v << 1) | x; b->bit++; } return v; }

// ---------- VP9 ----------
typedef struct { int profile, bitDepth, colorSpace, fullRange, ssx, ssy, w, h, keyFrame, showFrame, showExisting; } VP9Hdr;
static VP9Hdr vp9_hdr(NSData *f) {
    VP9Hdr h = {0}; BR b = {f.bytes, f.length, 0};
    h.bitDepth = 8; h.ssx = h.ssy = 1;
    rb(&b, 2); int lo = rb(&b, 1), hi = rb(&b, 1); h.profile = (hi << 1) | lo;
    if (h.profile == 3) rb(&b, 1);
    h.showExisting = rb(&b, 1);
    if (h.showExisting) return h;
    h.keyFrame = rb(&b, 1) == 0; h.showFrame = rb(&b, 1); rb(&b, 1);
    if (!h.keyFrame) return h;
    rb(&b, 24);
    if (h.profile >= 2) h.bitDepth = rb(&b, 1) ? 12 : 10;
    h.colorSpace = rb(&b, 3);
    if (h.colorSpace != 7) { h.fullRange = rb(&b, 1); if (h.profile == 1 || h.profile == 3) { h.ssx = rb(&b, 1); h.ssy = rb(&b, 1); rb(&b, 1); } }
    else { h.fullRange = 1; if (h.profile == 1 || h.profile == 3) { h.ssx = h.ssy = 0; rb(&b, 1); } }
    h.w = rb(&b, 16) + 1; h.h = rb(&b, 16) + 1;
    return h;
}
static NSArray<NSData *> *vp9_split(NSData *f) { // frames inside a superframe (or the frame itself)
    const uint8_t *p = f.bytes; size_t n = f.length;
    if (n < 2) return @[f];
    uint8_t m = p[n - 1];
    if ((m & 0xE0) != 0xC0) return @[f];
    int frames = (m & 7) + 1, mag = ((m >> 3) & 3) + 1; size_t idx = 2 + (size_t)mag * frames;
    if (idx > n || p[n - idx] != m) return @[f];
    NSMutableArray *out = [NSMutableArray array]; size_t o = 0; const uint8_t *x = p + n - idx + 1;
    for (int i = 0; i < frames; i++) { size_t sz = 0; for (int k = 0; k < mag; k++) sz |= (size_t)x[i * mag + k] << (8 * k); if (sz > n - idx - o) break; if (sz) [out addObject:[f subdataWithRange:NSMakeRange(o, sz)]]; o += sz; }
    return out;
}
static NSData *vpcc(VP9Hdr h) {
    static const uint8_t prim[8] = {2, 6, 1, 6, 7, 9, 2, 1}, trc[8] = {2, 6, 1, 6, 7, 1, 2, 13}, mat[8] = {2, 6, 1, 6, 7, 9, 2, 0};
    int chroma = (h.ssx && h.ssy) ? 1 : (h.ssx ? 2 : 3);
    uint8_t v[12] = {1, 0, 0, 0, (uint8_t)h.profile, 10, (uint8_t)((h.bitDepth << 4) | (chroma << 1) | h.fullRange), prim[h.colorSpace & 7], trc[h.colorSpace & 7], mat[h.colorSpace & 7], 0, 0};
    return [NSData dataWithBytes:v length:12];
}

// ---------- AV1 ----------
typedef struct { int type; size_t start, payload, end; } OBU;
static NSArray<NSValue *> *obus(NSData *tu) {
    NSMutableArray *out = [NSMutableArray array]; const uint8_t *p = tu.bytes; size_t n = tu.length, o = 0;
    while (o < n) {
        OBU u = {(p[o] >> 3) & 15, o, 0, 0};
        int ext = (p[o] >> 2) & 1, hasSize = (p[o] >> 1) & 1;
        size_t q = o + 1 + ext, sz = 0;
        if (hasSize) { int sh = 0; while (q < n) { uint8_t b = p[q++]; sz |= (size_t)(b & 0x7F) << sh; sh += 7; if (!(b & 0x80) || sh > 28) break; } } else sz = n > q ? n - q : 0;
        if (q > n || sz > n - q) break;
        u.payload = q; u.end = q + sz;
        [out addObject:[NSValue valueWithBytes:&u objCType:@encode(OBU)]];
        o = u.end;
    }
    return out;
}
typedef struct { int profile, level, tier, highBitdepth, twelveBit, mono, ssx, ssy, chromaPos, w, h, filmGrain, cp, tc, mc; } AV1Seq;
static AV1Seq av1_seq(const uint8_t *p, size_t n) {
    AV1Seq s = {0}; BR b = {p, n, 0};
    s.profile = rb(&b, 3); rb(&b, 1); int reduced = rb(&b, 1), dm = 0, bdl = 0;
    if (reduced) s.level = rb(&b, 5);
    else {
        if (rb(&b, 1)) { rb(&b, 32); rb(&b, 32); if (rb(&b, 1)) { int lz = 0; while (lz < 32 && !rb(&b, 1)) lz++; rb(&b, lz); } dm = rb(&b, 1); if (dm) { bdl = rb(&b, 5) + 1; rb(&b, 32); rb(&b, 5); rb(&b, 5); } }
        int idd = rb(&b, 1), ops = rb(&b, 5) + 1;
        for (int i = 0; i < ops; i++) {
            rb(&b, 12); int lvl = rb(&b, 5), tier = lvl > 7 ? rb(&b, 1) : 0;
            if (i == 0) { s.level = lvl; s.tier = tier; }
            if (dm && rb(&b, 1)) { rb(&b, bdl); rb(&b, bdl); rb(&b, 1); }
            if (idd && rb(&b, 1)) rb(&b, 4);
        }
    }
    int wb = rb(&b, 4) + 1, hb = rb(&b, 4) + 1;
    s.w = rb(&b, wb) + 1; s.h = rb(&b, hb) + 1;
    if (!reduced && rb(&b, 1)) { rb(&b, 4); rb(&b, 3); }
    rb(&b, 3);
    if (!reduced) {
        rb(&b, 4); int oh = rb(&b, 1); if (oh) rb(&b, 2);
        int force = rb(&b, 1) ? 2 : rb(&b, 1);
        if (force > 0) { if (!rb(&b, 1)) rb(&b, 1); }
        if (oh) rb(&b, 3);
    }
    rb(&b, 3);
    s.highBitdepth = rb(&b, 1);
    if (s.profile == 2 && s.highBitdepth) s.twelveBit = rb(&b, 1);
    s.mono = s.profile == 1 ? 0 : rb(&b, 1);
    s.cp = s.tc = s.mc = 2;
    if (rb(&b, 1)) { s.cp = rb(&b, 8); s.tc = rb(&b, 8); s.mc = rb(&b, 8); }
    if (s.mono) { rb(&b, 1); s.ssx = s.ssy = 1; }
    else if (s.cp == 1 && s.tc == 13 && s.mc == 0) { s.ssx = s.ssy = 0; }
    else {
        rb(&b, 1);
        if (s.profile == 0) s.ssx = s.ssy = 1; else if (s.profile == 1) s.ssx = s.ssy = 0;
        else if (s.twelveBit) { s.ssx = rb(&b, 1); s.ssy = s.ssx ? rb(&b, 1) : 0; } else { s.ssx = 1; s.ssy = 0; }
        if (s.ssx && s.ssy) s.chromaPos = rb(&b, 2);
    }
    rb(&b, 1); s.filmGrain = rb(&b, 1);
    return s;
}

// ---------- decode harness ----------
typedef struct { atomic_int ok, err, nullOK; atomic_int firstErr; int w, h, lastW, lastH, sizes; OSType pf; int n; int64_t order[512]; uint32_t infoOr; } Res;
static int gAllowDims; // set kVTDecompressionPropertyKey_AllowBitstreamToChangeFrameDimensions on the session
static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    Res *r = ctx;
    r->infoOr |= info;
    if (status) { int z = 0; atomic_compare_exchange_strong(&r->firstErr, &z, status); atomic_fetch_add(&r->err, 1); return; }
    if (!img) { atomic_fetch_add(&r->nullOK, 1); return; }
    int n = atomic_fetch_add(&r->ok, 1);
    if (n < 512) r->order[n] = pts.value;
    int w = (int)CVPixelBufferGetWidth(img), h = (int)CVPixelBufferGetHeight(img);
    if (n == 0) { r->w = w; r->h = h; r->pf = CVPixelBufferGetPixelFormatType(img); }
    if (w != r->lastW || h != r->lastH) { r->sizes++; r->lastW = w; r->lastH = h; }
}

static void run(const char *label, CMVideoFormatDescriptionRef fmt, OSStatus fmtStatus, NSDictionary *spec, NSArray<NSData *> *frames, NSArray<NSNumber *> *pts, VTDecodeFrameFlags flags) {
    if (!fmt) { printf("  %-58s format description -> %d\n", label, (int)fmtStatus); return; }
    Res *r = calloc(1, sizeof *r);
    VTDecompressionOutputCallbackRecord rec = {cb, r};
    VTDecompressionSessionRef ses = NULL;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses);
    if (st) { printf("  %-58s VTDecompressionSessionCreate -> %d\n", label, (int)st); return; }
    OSStatus allow = gAllowDims ? VTSessionSetProperty(ses, kVTDecompressionPropertyKey_AllowBitstreamToChangeFrameDimensions, kCFBooleanTrue) : 0;
    CFTypeRef hw = NULL, sb1 = NULL;
    VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
    VTSessionCopyProperty(ses, CFSTR("UsingSandboxedVideoDecoder"), NULL, &sb1);
    OSStatus callErr = 0; int callErrs = 0;
    double t0 = vtp_now();
    for (NSUInteger i = 0; i < frames.count; i++) {
        NSData *f = frames[i];
        if (!f.length) continue;
        CMSampleBufferRef sb = vtp_sample_raw(f.bytes, f.length, fmt, pts ? pts[i].longLongValue : (int64_t)i, pts ? pts[i].longLongValue : (int64_t)i, 1, 1000);
        OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, flags, (void *)(intptr_t)i, NULL);
        if (ds) { callErrs++; if (!callErr) callErr = ds; }
        CFRelease(sb);
    }
    VTDecompressionSessionWaitForAsynchronousFrames(ses);
    double dt = vtp_now() - t0;
    int ok = atomic_load(&r->ok), mono = 1;
    for (int i = 1; i < ok && i < 512; i++) if (r->order[i] < r->order[i - 1]) mono = 0;
    printf("  %-58s create 0, HW=%s sandboxed=%s; %lu samples in: call errors %d (first %d); images out %d, ok-without-image %d, error callbacks %d (first %d); output '%s' %dx%d, %d distinct buffer sizes (last %dx%d)%s; pts ascending: %s; %.1f ms/sample\n",
           label, hw == kCFBooleanTrue ? "yes" : "no", sb1 == kCFBooleanTrue ? "yes" : sb1 == kCFBooleanFalse ? "no" : "?", (unsigned long)frames.count, callErrs, (int)callErr, ok, atomic_load(&r->nullOK), atomic_load(&r->err), atomic_load(&r->firstErr),
           vtp_4cc(r->pf), r->w, r->h, r->sizes, r->lastW, r->lastH, gAllowDims ? [[NSString stringWithFormat:@" [set AllowBitstreamToChangeFrameDimensions -> %d]", (int)allow] UTF8String] : "", ok > 1 ? (mono ? "yes" : "NO") : "-", dt * 1e3 / (frames.count ? frames.count : 1));
    VTDecompressionSessionInvalidate(ses);
    CFRelease(ses);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        NSString *EN = (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder, *RQ = (__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder;
        BOOL registered = NO;
        for (int a = 1; a < argc; a++) {
            NSData *file = [NSData dataWithContentsOfFile:@(argv[a])];
            Clip c = {0, 0, 0, [NSMutableArray array], [NSMutableArray array]};
            int64_t ct = 0;
            if (!parse_ivf(file, &c)) parse_ebml(file, 0, file.length, &c, &ct, 0);
            const char *name = strrchr(argv[a], '/') ? strrchr(argv[a], '/') + 1 : argv[a];
            if (!c.codec || !c.frames.count) { printf("== %s: could not parse (codec %s, %lu frames)\n", name, vtp_4cc(c.codec), (unsigned long)c.frames.count); continue; }
            OSStatus fs = 0;
            if (c.codec == 'vp09') {
                VP9Hdr h = vp9_hdr(c.frames[0]);
                int supers = 0, hidden = 0, showExisting = 0, inner = 0;
                NSMutableArray<NSData *> *split = [NSMutableArray array]; NSMutableArray<NSNumber *> *splitPts = [NSMutableArray array];
                for (NSUInteger i = 0; i < c.frames.count; i++) {
                    NSArray<NSData *> *parts = vp9_split(c.frames[i]);
                    if (parts.count > 1) supers++;
                    for (NSData *p in parts) { VP9Hdr ph = vp9_hdr(p); inner++; if (ph.showExisting) showExisting++; else if (!ph.showFrame) hidden++; [split addObject:p]; [splitPts addObject:c.pts[i]]; }
                }
                printf("== %s: VP9 profile %d, %d-bit, %dx%d, color_space %d, %s range, subsampling %d%d; %lu container samples = %d frames (%d superframes, %d hidden frames, %d show_existing_frame) ==\n",
                       name, h.profile, h.bitDepth, h.w, h.h, h.colorSpace, h.fullRange ? "full" : "video", h.ssx, h.ssy, (unsigned long)c.frames.count, inner, supers, hidden, showExisting);
                NSData *cfg = vpcc(h);
                CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms_cfg('vp09', h.w, h.h, cfg, nil, &fs), bare = vtp_fmt_atoms_cfg('vp09', h.w, h.h, nil, nil, &fs);
                if (!registered) {
                    printf("  VTIsHardwareDecodeSupported('vp09') before registration: %d\n", VTIsHardwareDecodeSupported('vp09'));
                    run("BEFORE VTRegisterSupplementalVideoDecoderIfAvailable:", fmt, fs, nil, c.frames, c.pts, 0);
                    VTRegisterSupplementalVideoDecoderIfAvailable('vp09'); registered = YES;
                    printf("  VTIsHardwareDecodeSupported('vp09') after registration: %d\n", VTIsHardwareDecodeSupported('vp09'));
                }
                run("synthesized vpcC, default spec, sync:", fmt, fs, nil, c.frames, c.pts, 0);
                run("synthesized vpcC, default spec, async:", fmt, fs, nil, c.frames, c.pts, kVTDecodeFrame_EnableAsynchronousDecompression);
                run("synthesized vpcC, Require hardware:", fmt, fs, @{RQ: @YES}, c.frames, c.pts, 0);
                run("synthesized vpcC, Enable hardware = false:", fmt, fs, @{EN: @NO}, c.frames, c.pts, 0);
                run("no vpcC (no extension atoms):", bare, fs, nil, c.frames, c.pts, 0);
                gAllowDims = 1; run("vpcC + AllowBitstreamToChangeFrameDimensions = true:", fmt, fs, nil, c.frames, c.pts, 0); gAllowDims = 0;
                if (supers) {
                    run("superframes split into separate samples (hw default):", fmt, fs, nil, split, splitPts, 0);
                    run("superframes split into separate samples (software):", fmt, fs, @{EN: @NO}, split, splitPts, 0);
                }
            } else {
                AV1Seq s = {0}; NSData *seqOBU = nil; int tusWithSeq = 0, multiFrameTUs = 0, hasTD = 0; size_t maxObus = 0;
                NSMutableArray<NSData *> *noTD = [NSMutableArray array], *perOBU = [NSMutableArray array]; NSMutableArray<NSNumber *> *perOBUpts = [NSMutableArray array];
                for (NSUInteger i = 0; i < c.frames.count; i++) {
                    NSData *tu = c.frames[i]; NSMutableData *stripped = [NSMutableData data]; int framesHere = 0, seqHere = 0;
                    NSArray *list = obus(tu);
                    if (list.count > maxObus) maxObus = list.count;
                    for (NSValue *v in list) {
                        OBU u; [v getValue:&u];
                        if (u.type == 1) { seqHere = 1; if (!seqOBU) { seqOBU = [tu subdataWithRange:NSMakeRange(u.start, u.end - u.start)]; s = av1_seq((const uint8_t *)tu.bytes + u.payload, u.end - u.payload); } }
                        if (u.type == 6 || u.type == 3) framesHere++;
                        if (u.type == 2) { hasTD = 1; continue; }
                        [stripped appendBytes:(const uint8_t *)tu.bytes + u.start length:u.end - u.start];
                        [perOBU addObject:[tu subdataWithRange:NSMakeRange(u.start, u.end - u.start)]]; [perOBUpts addObject:c.pts[i]];
                    }
                    tusWithSeq += seqHere; if (framesHere > 1) multiFrameTUs++;
                    [noTD addObject:stripped];
                }
                if (!seqOBU) { printf("== %s: AV1 but no sequence header OBU found\n", name); continue; }
                printf("== %s: AV1 profile %d level_idx %d tier %d, %d-bit, max %dx%d, mono %d, subsampling %d%d, film grain %d; %lu temporal units (%d carry a sequence header, %d hold more than one frame, temporal delimiters %s, up to %zu OBUs per unit) ==\n",
                       name, s.profile, s.level, s.tier, s.twelveBit ? 12 : s.highBitdepth ? 10 : 8, s.w, s.h, s.mono, s.ssx, s.ssy, s.filmGrain, (unsigned long)c.frames.count, tusWithSeq, multiFrameTUs, hasTD ? "present" : "absent", maxObus);
                uint8_t head[4] = {0x81, (uint8_t)((s.profile << 5) | s.level), (uint8_t)((s.tier << 7) | (s.highBitdepth << 6) | (s.twelveBit << 5) | (s.mono << 4) | (s.ssx << 3) | (s.ssy << 2) | s.chromaPos), 0};
                NSData *short4 = [NSData dataWithBytes:head length:4];
                NSMutableData *full = [NSMutableData dataWithData:short4]; [full appendData:seqOBU];
                CMVideoFormatDescriptionRef fFull = vtp_fmt_atoms_cfg('av01', s.w, s.h, full, nil, &fs), fShort = vtp_fmt_atoms_cfg('av01', s.w, s.h, short4, nil, &fs), fBare = vtp_fmt_atoms_cfg('av01', s.w, s.h, nil, nil, &fs);
                printf("  VTIsHardwareDecodeSupported('av01') = %d; av1C built here: %lu bytes with the sequence header OBU appended, 4 bytes without\n", VTIsHardwareDecodeSupported('av01'), (unsigned long)full.length);
                run("av1C + sequence header OBU, default spec, sync:", fFull, fs, nil, c.frames, c.pts, 0);
                run("av1C + sequence header OBU, default spec, async:", fFull, fs, nil, c.frames, c.pts, kVTDecodeFrame_EnableAsynchronousDecompression);
                run("av1C + sequence header OBU, Require hardware:", fFull, fs, @{RQ: @YES}, c.frames, c.pts, 0);
                run("av1C + sequence header OBU, Enable hardware = false:", fFull, fs, @{EN: @NO}, c.frames, c.pts, 0);
                run("av1C 4 bytes only (no configOBUs):", fShort, fs, nil, c.frames, c.pts, 0);
                run("no av1C at all:", fBare, fs, nil, c.frames, c.pts, 0);
                gAllowDims = 1; run("av1C + seq hdr + AllowBitstreamToChangeFrameDimensions:", fFull, fs, nil, c.frames, c.pts, 0); gAllowDims = 0;
                run("temporal delimiter OBUs stripped from every unit:", fFull, fs, nil, noTD, c.pts, 0);
                run("every OBU submitted as its own sample:", fFull, fs, nil, perOBU, perOBUpts, 0);
                if (c.frames.count > 2) {
                    NSArray *tail = [c.frames subarrayWithRange:NSMakeRange(1, c.frames.count - 1)], *tailPts = [c.pts subarrayWithRange:NSMakeRange(1, c.pts.count - 1)];
                    run("starting at the 2nd temporal unit (no key frame / seq hdr):", fFull, fs, nil, tail, tailPts, 0);
                }
            }
        }
    }
    return 0;
}
