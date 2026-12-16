// Shared helpers for the VTCompressionSession probes. Header-only, no ARC.
// Build any probe with:
//   /usr/bin/clang -O2 -fno-objc-arc -Wall -Wno-unused-function -o OUT probe.m \
//     -framework Foundation -framework VideoToolbox -framework CoreMedia \
//     -framework CoreVideo -framework CoreFoundation -framework IOSurface
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurface.h>
#include <mach/mach_time.h>
#include <sys/resource.h>
#include <pthread.h>
#include <libproc.h>
#include <math.h>

static double now_s(void) {
    static mach_timebase_info_data_t tb;
    if (tb.denom == 0) mach_timebase_info(&tb);
    return (double)mach_absolute_time() * tb.numer / tb.denom / 1e9;
}

static const char *fcc(uint32_t v) {
    static char bufs[8][8];
    static int i = 0;
    char *b = bufs[i++ & 7];
    b[0] = (v >> 24) & 0xff; b[1] = (v >> 16) & 0xff; b[2] = (v >> 8) & 0xff; b[3] = v & 0xff; b[4] = 0;
    for (int k = 0; k < 4; k++) if (b[k] < 32 || b[k] > 126) { snprintf(b, 8, "%u", v); break; }
    return b;
}

static const char *vt_err_name(OSStatus s) {
    switch (s) {
        case 0: return "noErr";
        case -12900: return "kVTPropertyNotSupportedErr";
        case -12901: return "kVTPropertyReadOnlyErr";
        case -12902: return "kVTParameterErr";
        case -12903: return "kVTInvalidSessionErr";
        case -12904: return "kVTAllocationFailedErr";
        case -12905: return "kVTPixelTransferNotSupportedErr";
        case -12906: return "kVTCouldNotFindVideoDecoderErr";
        case -12907: return "kVTCouldNotCreateInstanceErr";
        case -12908: return "kVTCouldNotFindVideoEncoderErr";
        case -12909: return "kVTVideoDecoderBadDataErr";
        case -12910: return "kVTVideoDecoderUnsupportedDataFormatErr";
        case -12911: return "kVTVideoDecoderMalfunctionErr";
        case -12912: return "kVTVideoEncoderMalfunctionErr";
        case -12913: return "kVTVideoDecoderNotAvailableNowErr";
        case -12915: return "kVTVideoEncoderNotAvailableNowErr";
        case -12916: return "kVTFormatDescriptionChangeNotSupportedErr";
        case -12210: return "kVTVideoDecoderAuthorizationErr";
        case -12211: return "kVTVideoEncoderAuthorizationErr";
        case -17691: return "kVTSessionMalfunctionErr";
        case -17693: return "kVTVideoEncoderNeedsRosettaErr";
        case -50: return "paramErr";
        case -8960: return "codecErr(-8960)";
        case -8961: return "noCodecErr(-8961)";
        case -8969: return "codecBadDataErr(-8969)";
        case -8970: return "codecDataVersErr(-8970)";
        case -8971: return "codecExtensionNotFoundErr(-8971)";
        case -6661: return "kCVReturnInvalidArgument";
        case -6662: return "kCVReturnAllocationFailed";
        case -6680: return "kCVReturnInvalidPixelFormat";
        case -6681: return "kCVReturnInvalidSize";
        default: { static char b[4][32]; static int i; char *p = b[i++ & 3]; snprintf(p, 32, "status(%d)", (int)s); return p; }
    }
}

// ---------- CPU accounting ----------
static double self_cpu_s(void) {
    struct rusage ru; getrusage(RUSAGE_SELF, &ru);
    return ru.ru_utime.tv_sec + ru.ru_utime.tv_usec / 1e6 + ru.ru_stime.tv_sec + ru.ru_stime.tv_usec / 1e6;
}
// CPU seconds (user+system) used by the VTEncoderXPCService instance(s) that work for THIS process.
// Software encoders run in that XPC service, so their CPU time does not show up in getrusage(RUSAGE_SELF).
// "Works for this process" = same responsible process (responsibility_get_pid_responsible_for_pid(), a libsystem
// function with no public header, looked up with dlsym: measurement aid only, never something a product should
// call) AND started no earlier than this process. Another probe started by the same app during the measurement
// would still be counted.
// If the symbol is missing, every VTEncoderXPCService on the machine is summed and g_xpc_filter_ok stays false.
// Accounting is per pid, so a service process that exits between two snapshots cannot make a delta negative.
#include <dlfcn.h>
typedef struct { pid_t pid[256]; double cpu[256]; int n; } XpcSnap;
static bool g_xpc_filter_ok = false;
static XpcSnap xpc_snapshot(void) {
    static mach_timebase_info_data_t tb;
    if (tb.denom == 0) mach_timebase_info(&tb);
    static pid_t (*responsible)(pid_t) = NULL; static bool looked = false;
    if (!looked) { looked = true; responsible = (pid_t (*)(pid_t))dlsym(RTLD_DEFAULT, "responsibility_get_pid_responsible_for_pid"); g_xpc_filter_ok = responsible != NULL; }
    XpcSnap sn; sn.n = 0;
    int n = proc_listallpids(NULL, 0);
    pid_t *pids = calloc(n + 64, sizeof(pid_t));
    n = proc_listallpids(pids, (n + 64) * sizeof(pid_t));
    for (int i = 0; i < n && sn.n < 256; i++) {
        char pname[256] = {0};
        if (proc_name(pids[i], pname, sizeof pname) <= 0) continue;
        if (strcmp(pname, "VTEncoderXPCService") != 0) continue;
        if (responsible) {
            // The service's "responsible" process is the app that launched this probe (not the probe itself), so
            // match on that and additionally require that the service was started after this process.
            if (responsible(pids[i]) != responsible(getpid())) continue;
            struct proc_bsdinfo bi, me;
            if (proc_pidinfo(pids[i], PROC_PIDTBSDINFO, 0, &bi, sizeof bi) != sizeof bi) continue;
            if (proc_pidinfo(getpid(), PROC_PIDTBSDINFO, 0, &me, sizeof me) != sizeof me) continue;
            if (bi.pbi_start_tvsec < me.pbi_start_tvsec) continue;
        }
        struct rusage_info_v2 ri;
        if (proc_pid_rusage(pids[i], RUSAGE_INFO_V2, (rusage_info_t *)&ri) != 0) continue;
        sn.pid[sn.n] = pids[i];
        sn.cpu[sn.n] = (double)(ri.ri_user_time + ri.ri_system_time) * tb.numer / tb.denom / 1e9;
        sn.n++;
    }
    free(pids);
    return sn;
}
// CPU seconds consumed between `before` and now.
static double xpc_delta(XpcSnap *before, int *nprocs) {
    XpcSnap now = xpc_snapshot(); double d = 0;
    for (int i = 0; i < now.n; i++) {
        double prev = 0;
        for (int j = 0; j < before->n; j++) if (before->pid[j] == now.pid[i]) prev = before->cpu[j];
        if (now.cpu[i] > prev) d += now.cpu[i] - prev;
    }
    if (nprocs) *nprocs = now.n;
    return d;
}

// ---------- pixel buffers ----------
static CVPixelBufferRef make_buffer(int w, int h, OSType fmt, bool iosurface) {
    NSMutableDictionary *attrs = [NSMutableDictionary dictionary];
    if (iosurface) attrs[(id)kCVPixelBufferIOSurfacePropertiesKey] = @{};
    CVPixelBufferRef pb = NULL;
    CVReturn r = CVPixelBufferCreate(NULL, w, h, fmt, (CFDictionaryRef)attrs, &pb);
    if (r != kCVReturnSuccess) { fprintf(stderr, "CVPixelBufferCreate(%dx%d %s) failed %d\n", w, h, fcc(fmt), r); return NULL; }
    return pb;
}

static int g_temporal_noise = 0; // set >0 before filling frames to add unpredictable per-frame noise
static inline uint8_t luma_at(int x, int y, int w, int h, int idx) {
    // moving diagonal gradient + moving bright box + fixed texture
    int v = ((x + 2 * idx) * 180 / (w > 0 ? w : 1) + (y + idx) * 40 / (h > 0 ? h : 1)) & 0xff;
    v = 40 + (v * 150) / 255;
    int bx = (idx * 7) % (w > 64 ? w - 64 : 1), by = (idx * 3) % (h > 64 ? h - 64 : 1);
    if (x >= bx && x < bx + 64 && y >= by && y < by + 64) v = 220;
    v += (int)(((uint32_t)(x * 73856093u) ^ (uint32_t)(y * 19349663u)) >> 28) - 8; // +-8 static texture
    if (g_temporal_noise) { // per-frame noise of amplitude +-g_temporal_noise: content no encoder can predict, so rate control has to work
        uint32_t hsh = (uint32_t)(x * 2654435761u) ^ (uint32_t)(y * 40503u * 65537u) ^ (uint32_t)(idx * 97531u * 7919u);
        hsh ^= hsh >> 15; hsh *= 2246822519u; hsh ^= hsh >> 13;
        v += (int)(hsh % (uint32_t)(2 * g_temporal_noise + 1)) - g_temporal_noise;
    }
    if (v < 16) v = 16;
    if (v > 235) v = 235;
    return (uint8_t)v;
}
static inline uint8_t cb_at(int x, int y, int w, int h, int idx) { return (uint8_t)(96 + (x * 64) / (w > 0 ? w : 1)); }
static inline uint8_t cr_at(int x, int y, int w, int h, int idx) { return (uint8_t)(96 + (y * 64) / (h > 0 ? h : 1) + (idx & 7)); }

// Fills 420v/420f (NV12), x420/xf20 (P010), BGRA/ARGB-like 32-bit BGRA, and 'v0a8'-style tri-planar (Y, CbCr, A).
static void fill_frame(CVPixelBufferRef pb, int idx) {
    OSType fmt = CVPixelBufferGetPixelFormatType(pb);
    int w = (int)CVPixelBufferGetWidth(pb), h = (int)CVPixelBufferGetHeight(pb);
    CVPixelBufferLockBaseAddress(pb, 0);
    if (fmt == kCVPixelFormatType_32BGRA) {
        uint8_t *base = CVPixelBufferGetBaseAddress(pb);
        size_t stride = CVPixelBufferGetBytesPerRow(pb);
        for (int y = 0; y < h; y++) {
            uint8_t *row = base + y * stride;
            for (int x = 0; x < w; x++) {
                // BT.709 limited-range YCbCr -> RGB so that the BGRA picture is the same picture as the NV12 one
                double Y = (luma_at(x, y, w, h, idx) - 16) * 1.164383;
                double Cb = cb_at(x / 2 * 2, y / 2 * 2, w, h, idx) - 128.0, Cr = cr_at(x / 2 * 2, y / 2 * 2, w, h, idx) - 128.0;
                double r = Y + 1.792741 * Cr, g = Y - 0.213249 * Cb - 0.532909 * Cr, b = Y + 2.112402 * Cb;
                row[4 * x + 0] = (uint8_t)fmin(255, fmax(0, b));
                row[4 * x + 1] = (uint8_t)fmin(255, fmax(0, g));
                row[4 * x + 2] = (uint8_t)fmin(255, fmax(0, r));
                // alpha: opaque except a transparent-ish band that moves
                row[4 * x + 3] = (uint8_t)(((x + idx * 4) % 256) < 64 ? 64 : 255);
            }
        }
    } else if (fmt == kCVPixelFormatType_420YpCbCr8Planar || fmt == kCVPixelFormatType_420YpCbCr8PlanarFullRange) { // I420: Y, Cb, Cr planes
        for (int pl = 0; pl < 3; pl++) {
            uint8_t *b = CVPixelBufferGetBaseAddressOfPlane(pb, pl); size_t st = CVPixelBufferGetBytesPerRowOfPlane(pb, pl);
            int pw = (int)CVPixelBufferGetWidthOfPlane(pb, pl), ph = (int)CVPixelBufferGetHeightOfPlane(pb, pl);
            for (int y = 0; y < ph; y++) for (int x = 0; x < pw; x++)
                b[y * st + x] = pl == 0 ? luma_at(x, y, w, h, idx) : pl == 1 ? cb_at(2 * x, 2 * y, w, h, idx) : cr_at(2 * x, 2 * y, w, h, idx);
        }
    } else if (CVPixelBufferIsPlanar(pb)) {
        size_t planes = CVPixelBufferGetPlaneCount(pb);
        bool ten = (fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange || fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange);
        uint8_t *yb = CVPixelBufferGetBaseAddressOfPlane(pb, 0);
        size_t ys = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
        for (int y = 0; y < h; y++) {
            if (ten) { uint16_t *row = (uint16_t *)(yb + y * ys); for (int x = 0; x < w; x++) row[x] = (uint16_t)(luma_at(x, y, w, h, idx) << 8); }
            else { uint8_t *row = yb + y * ys; for (int x = 0; x < w; x++) row[x] = luma_at(x, y, w, h, idx); }
        }
        if (planes >= 2) {
            uint8_t *cb = CVPixelBufferGetBaseAddressOfPlane(pb, 1);
            size_t cs = CVPixelBufferGetBytesPerRowOfPlane(pb, 1);
            int ch = (int)CVPixelBufferGetHeightOfPlane(pb, 1), cw = (int)CVPixelBufferGetWidthOfPlane(pb, 1);
            for (int y = 0; y < ch; y++) {
                if (ten) { uint16_t *row = (uint16_t *)(cb + y * cs); for (int x = 0; x < cw; x++) { row[2 * x] = (uint16_t)(cb_at(2 * x, 2 * y, w, h, idx) << 8); row[2 * x + 1] = (uint16_t)(cr_at(2 * x, 2 * y, w, h, idx) << 8); } }
                else { uint8_t *row = cb + y * cs; for (int x = 0; x < cw; x++) { row[2 * x] = cb_at(2 * x, 2 * y, w, h, idx); row[2 * x + 1] = cr_at(2 * x, 2 * y, w, h, idx); } }
            }
        }
        if (planes >= 3) { // alpha plane
            uint8_t *ab = CVPixelBufferGetBaseAddressOfPlane(pb, 2);
            size_t as = CVPixelBufferGetBytesPerRowOfPlane(pb, 2);
            for (int y = 0; y < h; y++) { uint8_t *row = ab + y * as; for (int x = 0; x < w; x++) row[x] = (uint8_t)(((x + idx * 4) % 256) < 64 ? 64 : 255); }
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, 0);
}

// ---------- encoder specs ----------
typedef enum { ENC_HW = 0, ENC_SW = 1, ENC_ANY = 2 } EncKind;
static NSMutableDictionary *enc_spec(EncKind k) {
    NSMutableDictionary *d = [NSMutableDictionary dictionary];
    if (k == ENC_HW) d[(id)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder] = @YES;
    if (k == ENC_SW) d[(id)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder] = @NO;
    return d;
}
static const char *kind_name(EncKind k) { return k == ENC_HW ? "hw" : k == ENC_SW ? "sw" : "any"; }

// ---------- output collection ----------
typedef struct {
    int src_index;          // from sourceFrameRefcon
    OSStatus status;
    VTEncodeInfoFlags flags;
    double t_out;           // wall clock at callback
    double pts, dts, dur;   // seconds; NAN if invalid
    size_t bytes;
    int not_sync;           // -1 absent, 0 false, 1 true
    int depends_on_others;  // same
    int depended_on;        // same
    int partial_sync;
    int temporal_level;     // -1 absent
    uint64_t thread_id;
    int qos;
    char thread_name[64];
    CMSampleBufferRef sbuf; // retained if collector->keep
} OutRec;

typedef struct {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    OutRec *recs;
    int count, cap;
    bool keep;
    double block_s;  // if >0, sleep this long in every callback (back-pressure test)
} Collector;

static void collector_init(Collector *c, bool keep) {
    memset(c, 0, sizeof *c);
    pthread_mutex_init(&c->mu, NULL);
    pthread_cond_init(&c->cv, NULL);
    c->cap = 4096; c->recs = calloc(c->cap, sizeof(OutRec)); c->keep = keep;
}
static void collector_free(Collector *c) {
    for (int i = 0; i < c->count; i++) if (c->recs[i].sbuf) CFRelease(c->recs[i].sbuf);
    free(c->recs);
}
static int cf_tri(CFDictionaryRef d, CFStringRef key) {
    if (!d) return -1;
    CFTypeRef v = CFDictionaryGetValue(d, key);
    if (!v) return -1;
    return CFBooleanGetValue((CFBooleanRef)v) ? 1 : 0;
}
static double t2s(CMTime t) { return CMTIME_IS_NUMERIC(t) ? CMTimeGetSeconds(t) : NAN; }

static void collector_callback(void *refcon, void *frameRefcon, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sbuf) {
    Collector *c = refcon;
    OutRec r; memset(&r, 0, sizeof r);
    r.src_index = (int)(intptr_t)frameRefcon; r.status = status; r.flags = flags; r.t_out = now_s();
    r.not_sync = r.depends_on_others = r.depended_on = r.partial_sync = -1; r.temporal_level = -1;
    r.pts = r.dts = r.dur = NAN;
    pthread_threadid_np(NULL, &r.thread_id);
    pthread_getname_np(pthread_self(), r.thread_name, sizeof r.thread_name);
    r.qos = (int)qos_class_self();
    if (sbuf) {
        r.pts = t2s(CMSampleBufferGetPresentationTimeStamp(sbuf));
        r.dts = t2s(CMSampleBufferGetDecodeTimeStamp(sbuf));
        r.dur = t2s(CMSampleBufferGetDuration(sbuf));
        r.bytes = CMSampleBufferGetTotalSampleSize(sbuf);
        CFArrayRef atts = CMSampleBufferGetSampleAttachmentsArray(sbuf, false);
        if (atts && CFArrayGetCount(atts) > 0) {
            CFDictionaryRef d = CFArrayGetValueAtIndex(atts, 0);
            r.not_sync = cf_tri(d, kCMSampleAttachmentKey_NotSync);
            r.depends_on_others = cf_tri(d, kCMSampleAttachmentKey_DependsOnOthers);
            r.depended_on = cf_tri(d, kCMSampleAttachmentKey_IsDependedOnByOthers);
            r.partial_sync = cf_tri(d, kCMSampleAttachmentKey_PartialSync);
            CFDictionaryRef tl = CFDictionaryGetValue(d, kCMSampleAttachmentKey_HEVCTemporalLevelInfo);
            if (tl) { CFNumberRef n = CFDictionaryGetValue(tl, kCMHEVCTemporalLevelInfoKey_TemporalLevel); if (n) CFNumberGetValue(n, kCFNumberIntType, &r.temporal_level); }
        }
        if (c->keep) r.sbuf = (CMSampleBufferRef)CFRetain(sbuf);
    }
    if (c->block_s > 0) usleep((useconds_t)(c->block_s * 1e6));
    pthread_mutex_lock(&c->mu);
    if (c->count < c->cap) c->recs[c->count++] = r;
    pthread_cond_broadcast(&c->cv);
    pthread_mutex_unlock(&c->mu);
}
static int collector_count(Collector *c) { pthread_mutex_lock(&c->mu); int n = c->count; pthread_mutex_unlock(&c->mu); return n; }

static OSStatus set_prop(VTCompressionSessionRef s, CFStringRef key, id value) {
    return VTSessionSetProperty(s, key, (CFTypeRef)value);
}
static id copy_prop(VTCompressionSessionRef s, CFStringRef key, OSStatus *st) {
    CFTypeRef v = NULL;
    OSStatus r = VTSessionCopyProperty(s, key, NULL, &v);
    if (st) *st = r;
    return [(id)v autorelease];
}
static const char *prop_str(VTCompressionSessionRef s, CFStringRef key) {
    OSStatus st; id v = copy_prop(s, key, &st);
    if (st != noErr) return vt_err_name(st);
    if (!v) return "NULL";
    return [[v description] UTF8String];
}

// Length-prefixed NAL walk. Returns number of NALs; fills types[] (H.264: nal_unit_type; HEVC: nal_unit_type) and, for HEVC, tids[].
// *ok is false if lengths do not tile the buffer exactly.
static int walk_nals(const uint8_t *p, size_t n, int lensize, bool hevc, int *types, int *tids, size_t *sizes, int max, bool *ok) {
    size_t off = 0; int cnt = 0; *ok = true;
    while (off + lensize <= n) {
        uint32_t len = 0;
        for (int i = 0; i < lensize; i++) len = (len << 8) | p[off + i];
        off += lensize;
        if (len == 0 || off + len > n) { *ok = false; break; }
        if (cnt < max) {
            if (hevc) { types[cnt] = (p[off] >> 1) & 0x3f; if (tids) tids[cnt] = (p[off + 1] & 7) - 1; }
            else { types[cnt] = p[off] & 0x1f; if (tids) tids[cnt] = (p[off] >> 5) & 3; /* nal_ref_idc */ }
            if (sizes) sizes[cnt] = len;
        }
        cnt++; off += len;
    }
    if (off != n) *ok = false;
    return cnt;
}

static NSData *sample_bytes(CMSampleBufferRef sbuf) {
    CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sbuf);
    size_t n = CMBlockBufferGetDataLength(bb);
    NSMutableData *d = [NSMutableData dataWithLength:n];
    CMBlockBufferCopyDataBytes(bb, 0, n, d.mutableBytes);
    return d;
}

// ---------- session helper ----------
// Creates a session with a Collector callback. props is an ordered array of [key, value] pairs so that
// set-order is deterministic; every failing set is printed (and counted in *nfail if non-NULL).
static VTCompressionSessionRef open_session(int w, int h, CMVideoCodecType codec, NSDictionary *spec, NSDictionary *srcAttrs,
                                            NSArray *props, Collector *c, OSStatus *st_out, int *nfail, bool quiet) {
    VTCompressionSessionRef s = NULL;
    OSStatus st = VTCompressionSessionCreate(NULL, w, h, codec, (CFDictionaryRef)spec, (CFDictionaryRef)srcAttrs, NULL,
                                             c ? collector_callback : NULL, c, &s);
    if (st_out) *st_out = st;
    if (st != noErr) { if (!quiet) printf("  create %dx%d %s -> %s\n", w, h, fcc(codec), vt_err_name(st)); return NULL; }
    int fails = 0;
    for (NSArray *kv in props) {
        OSStatus r = VTSessionSetProperty(s, (CFStringRef)kv[0], (CFTypeRef)kv[1]);
        if (r != noErr) { fails++; if (!quiet) printf("  set %s = %s -> %s\n", [kv[0] UTF8String], [[kv[1] description] UTF8String], vt_err_name(r)); }
    }
    if (nfail) *nfail = fails;
    return s;
}
static void close_session(VTCompressionSessionRef s) { if (s) { VTCompressionSessionInvalidate(s); CFRelease(s); } }

// A small ring of pre-rendered source frames so that frame generation is not on the measured path.
typedef struct { CVPixelBufferRef *bufs; int n; } FrameRing;
static FrameRing ring_make(int w, int h, OSType fmt, bool iosurface, int n) {
    FrameRing r; r.n = n; r.bufs = calloc(n, sizeof(CVPixelBufferRef));
    for (int i = 0; i < n; i++) { r.bufs[i] = make_buffer(w, h, fmt, iosurface); if (r.bufs[i]) fill_frame(r.bufs[i], i); }
    return r;
}
static void ring_free(FrameRing *r) { for (int i = 0; i < r->n; i++) if (r->bufs[i]) CVPixelBufferRelease(r->bufs[i]); free(r->bufs); }
// ping-pong index so that motion is continuous when the ring wraps
static CVPixelBufferRef ring_at(FrameRing *r, int i) { int p = 2 * r->n - 2; if (p <= 0) return r->bufs[0]; int k = i % p; return r->bufs[k < r->n ? k : p - k]; }

static OSStatus encode_idx(VTCompressionSessionRef s, CVPixelBufferRef pb, int idx, int fps, NSDictionary *frameProps, VTEncodeInfoFlags *flags) {
    return VTCompressionSessionEncodeFrame(s, pb, CMTimeMake(idx, fps), CMTimeMake(1, fps), (CFDictionaryRef)frameProps, (void *)(intptr_t)idx, flags);
}
static NSString *hexn(const uint8_t *p, size_t n, size_t max) {
    NSMutableString *s = [NSMutableString string];
    for (size_t i = 0; i < n && i < max; i++) [s appendFormat:@"%02x", p[i]];
    if (n > max) [s appendString:@".."];
    return s;
}
