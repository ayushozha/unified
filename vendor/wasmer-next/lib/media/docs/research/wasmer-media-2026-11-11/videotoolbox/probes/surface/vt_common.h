// Shared helpers for the VideoToolbox "surface" probes.
// No ffmpeg on this machine: test streams are produced with VTCompressionSession itself.
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#include <mach/mach_time.h>
#include <pthread.h>

static inline double now_ms(void) {
    static mach_timebase_info_data_t tb;
    if (tb.denom == 0) mach_timebase_info(&tb);
    return (double)mach_absolute_time() * tb.numer / tb.denom / 1e6;
}

static inline const char *fcc(uint32_t c, char *buf) {
    buf[0] = (char)(c >> 24); buf[1] = (char)(c >> 16); buf[2] = (char)(c >> 8); buf[3] = (char)c; buf[4] = 0;
    for (int i = 0; i < 4; i++) if (buf[i] < 32 || buf[i] > 126) buf[i] = '?';
    return buf;
}

static inline const char *cfstr(CFTypeRef v, char *buf, size_t n) {
    if (!v) { snprintf(buf, n, "(null)"); return buf; }
    CFStringRef d = (CFGetTypeID(v) == CFStringGetTypeID()) ? CFRetain(v) : CFCopyDescription(v);
    if (!CFStringGetCString(d, buf, (CFIndex)n, kCFStringEncodingUTF8)) snprintf(buf, n, "(unprintable)");
    CFRelease(d);
    for (char *p = buf; *p; p++) if (*p == '\n' || *p == '\t') *p = ' ';
    return buf;
}

// ---------- synthetic source frames ----------

// Optional CVBuffer attachments (colour tags) applied to every frame make_frame() returns.
static NSDictionary *gFrameAttachments = nil;

// IOSurface-backed biplanar 4:2:0 buffer (8-bit '420v'/'420f' or 10-bit 'x420') with a moving pattern.
static inline CVPixelBufferRef make_frame(int w, int h, int idx, OSType fmt) {
    NSDictionary *attrs = @{ (id)kCVPixelBufferIOSurfacePropertiesKey : @{} };
    CVPixelBufferRef pb = NULL;
    if (CVPixelBufferCreate(NULL, w, h, fmt, (__bridge CFDictionaryRef)attrs, &pb) != kCVReturnSuccess) return NULL;
    CVPixelBufferLockBaseAddress(pb, 0);
    int bytes = (fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange) ? 2 : 1;
    uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(pb, 0);
    size_t ys = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
    uint32_t seed = 12345u + (uint32_t)idx * 2654435761u;
    for (int r = 0; r < h; r++) {
        for (int c = 0; c < w; c++) {
            int v = 40 + ((c + idx * 7) * 150 / w) % 150;            // scrolling ramp
            int bx = (idx * 13) % (w - 96), by = (idx * 5) % (h - 96); // moving box
            if (c >= bx && c < bx + 96 && r >= by && r < by + 96) v = 220;
            seed = seed * 1664525u + 1013904223u;
            v += (int)((seed >> 28) & 3);                              // a little noise
            if (bytes == 1) y[r * ys + c] = (uint8_t)v;
            else ((uint16_t *)(y + r * ys))[c] = (uint16_t)(v << 8);
        }
    }
    uint8_t *uv = CVPixelBufferGetBaseAddressOfPlane(pb, 1);
    size_t uvs = CVPixelBufferGetBytesPerRowOfPlane(pb, 1);
    for (int r = 0; r < h / 2; r++) {
        for (int c = 0; c < w / 2; c++) {
            int u = 96 + (c * 64 / (w / 2)), v = 96 + (r * 64 / (h / 2));
            if (bytes == 1) { uv[r * uvs + 2 * c] = (uint8_t)u; uv[r * uvs + 2 * c + 1] = (uint8_t)v; }
            else { uint16_t *p = (uint16_t *)(uv + r * uvs); p[2 * c] = (uint16_t)(u << 8); p[2 * c + 1] = (uint16_t)(v << 8); }
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, 0);
    if (gFrameAttachments) CVBufferSetAttachments(pb, (__bridge CFDictionaryRef)gFrameAttachments, kCVAttachmentMode_ShouldPropagate);
    return pb;
}

// ---------- encoded stream produced by VTCompressionSession ----------

typedef struct {
    uint8_t *data; size_t size;
    CMTime pts, dts, dur;
    int sync;             // 1 = sync sample (kCMSampleAttachmentKey_NotSync absent/false)
    int dependsOnOthers;  // -1 absent, 0 false, 1 true
    int isDependedOn;     // -1 absent, 0 false, 1 true
} EncSample;

typedef struct {
    EncSample *s; int n, cap;
    CMFormatDescriptionRef fmt;
    OSStatus firstErr; int dropped;
    pthread_mutex_t mu;
    uint64_t cbThread;    // thread id of the last output callback
} EncOut;

static inline int tri(CFDictionaryRef d, CFStringRef k) {
    CFBooleanRef b = d ? CFDictionaryGetValue(d, k) : NULL;
    return b ? (CFBooleanGetValue(b) ? 1 : 0) : -1;
}

static inline void enc_collect(EncOut *o, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sb) {
    pthread_mutex_lock(&o->mu);
    pthread_threadid_np(NULL, &o->cbThread);
    if (status != noErr && o->firstErr == noErr) o->firstErr = status;
    if (flags & kVTEncodeInfo_FrameDropped) o->dropped++;
    if (status == noErr && sb) {
        if (!o->fmt) o->fmt = CFRetain(CMSampleBufferGetFormatDescription(sb));
        if (o->n == o->cap) { o->cap = o->cap ? o->cap * 2 : 64; o->s = realloc(o->s, sizeof(EncSample) * (size_t)o->cap); }
        EncSample *e = &o->s[o->n++];
        CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sb);
        e->size = CMBlockBufferGetDataLength(bb);
        e->data = malloc(e->size);
        CMBlockBufferCopyDataBytes(bb, 0, e->size, e->data);
        e->pts = CMSampleBufferGetPresentationTimeStamp(sb);
        e->dts = CMSampleBufferGetDecodeTimeStamp(sb);
        e->dur = CMSampleBufferGetDuration(sb);
        CFArrayRef atts = CMSampleBufferGetSampleAttachmentsArray(sb, false);
        CFDictionaryRef a = (atts && CFArrayGetCount(atts)) ? CFArrayGetValueAtIndex(atts, 0) : NULL;
        e->sync = (tri(a, kCMSampleAttachmentKey_NotSync) == 1) ? 0 : 1;
        e->dependsOnOthers = tri(a, kCMSampleAttachmentKey_DependsOnOthers);
        e->isDependedOn = tri(a, kCMSampleAttachmentKey_IsDependedOnByOthers);
    }
    pthread_mutex_unlock(&o->mu);
}

static void enc_cb(void *refcon, void *frameRefcon, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sb) {
    (void)frameRefcon;
    enc_collect((EncOut *)refcon, status, flags, sb);
}

// Encodes nframes synthetic frames; returns the session-create or first error. Timescale 30000, 1001 per frame.
static inline OSStatus encode_stream(CMVideoCodecType codec, int w, int h, int nframes, OSType srcFmt,
                                     NSDictionary *spec, NSDictionary *props, EncOut *out) {
    memset(out, 0, sizeof(*out));
    pthread_mutex_init(&out->mu, NULL);
    VTCompressionSessionRef s = NULL;
    OSStatus st = VTCompressionSessionCreate(NULL, w, h, codec, (__bridge CFDictionaryRef)spec, NULL, NULL, enc_cb, out, &s);
    if (st != noErr) return st;
    for (NSString *k in props) {
        OSStatus ps = VTSessionSetProperty(s, (__bridge CFStringRef)k, (__bridge CFTypeRef)props[k]);
        if (ps != noErr) printf("  (encode_stream: set %s -> %d)\n", k.UTF8String, (int)ps);
    }
    for (int i = 0; i < nframes; i++) {
        CVPixelBufferRef pb = make_frame(w, h, i, srcFmt);
        st = VTCompressionSessionEncodeFrame(s, pb, CMTimeMake(1001 * i, 30000), CMTimeMake(1001, 30000), NULL, NULL, NULL);
        CVPixelBufferRelease(pb);
        if (st != noErr) break;
    }
    OSStatus cs = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    VTCompressionSessionInvalidate(s);
    CFRelease(s);
    if (st == noErr) st = cs;
    if (st == noErr) st = out->firstErr;
    return st;
}

static inline void encout_free(EncOut *o) {
    for (int i = 0; i < o->n; i++) free(o->s[i].data);
    free(o->s);
    if (o->fmt) CFRelease(o->fmt);
    memset(o, 0, sizeof(*o));
}

// One access unit -> CMSampleBuffer, copying the bytes into a CoreMedia-owned block (the simple, safe path).
static inline CMSampleBufferRef sample_from(const EncSample *e, CMFormatDescriptionRef fmt) {
    CMBlockBufferRef bb = NULL;
    if (CMBlockBufferCreateWithMemoryBlock(NULL, NULL, e->size, NULL, NULL, 0, e->size, kCMBlockBufferAssureMemoryNowFlag, &bb) != noErr) return NULL;
    CMBlockBufferReplaceDataBytes(e->data, bb, 0, e->size);
    CMSampleTimingInfo t = { e->dur, e->pts, e->dts };
    size_t sz = e->size;
    CMSampleBufferRef sb = NULL;
    CMSampleBufferCreateReady(NULL, bb, fmt, 1, 1, &t, 1, &sz, &sb);
    CFRelease(bb);
    if (sb && !e->sync) {
        CFMutableDictionaryRef a = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(CMSampleBufferGetSampleAttachmentsArray(sb, true), 0);
        CFDictionarySetValue(a, kCMSampleAttachmentKey_NotSync, kCFBooleanTrue);
        CFDictionarySetValue(a, kCMSampleAttachmentKey_DependsOnOthers, kCFBooleanTrue);
    }
    return sb;
}

static inline NSDictionary *bframe_props(CMVideoCodecType codec) {
    return @{
        (id)kVTCompressionPropertyKey_AllowFrameReordering : @YES,
        (id)kVTCompressionPropertyKey_RealTime : @NO,
        (id)kVTCompressionPropertyKey_MaxKeyFrameInterval : @30,
        (id)kVTCompressionPropertyKey_ExpectedFrameRate : @30,
        (id)kVTCompressionPropertyKey_AverageBitRate : @2000000,
        (id)kVTCompressionPropertyKey_ProfileLevel : (codec == kCMVideoCodecType_H264)
            ? (id)kVTProfileLevel_H264_High_AutoLevel : (id)kVTProfileLevel_HEVC_Main_AutoLevel,
    };
}
