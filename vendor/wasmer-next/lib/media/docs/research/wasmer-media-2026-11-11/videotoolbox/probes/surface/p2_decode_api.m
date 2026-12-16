// p2_decode_api: VTDecompressionSession function semantics that the headers leave open.
//  A  stream shape (B-frames from VTCompressionSession)
//  B  output order, callback thread, sync/async/temporal flags, NumberOfFramesBeingDecoded
//  C  CMBlockBuffer over caller memory: when does VideoToolbox drop its reference? is the data read later?
//  D  CopyBlackPixelBuffer, CanAcceptFormatDescription, output buffer shape
//  E  callback vs handler sessions, DecodeFrameWithOptions, multi-sample buffers
//  F  sample attachments: DoNotDisplay, DisplayImmediately, TrimDurationAtStart, DoNotOutputFrame flag
//  G  error codes for bad input and misuse
#import "vt_common.h"
#include <stdatomic.h>

static _Atomic int gSeq;

typedef struct {
    int idx; CMTime pts, dur; OSStatus st; VTDecodeInfoFlags flags; int hasImg;
    uint64_t tid; uint64_t sum; OSType fmt; int seq; int w, h;
} OutRec;
typedef struct { OutRec r[1024]; int n; pthread_mutex_t mu; } Outs;

static uint64_t luma_sum(CVImageBufferRef img) {
    CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    const uint8_t *y = CVPixelBufferIsPlanar(img) ? CVPixelBufferGetBaseAddressOfPlane(img, 0) : CVPixelBufferGetBaseAddress(img);
    size_t stride = CVPixelBufferIsPlanar(img) ? CVPixelBufferGetBytesPerRowOfPlane(img, 0) : CVPixelBufferGetBytesPerRow(img);
    size_t w = CVPixelBufferGetWidth(img), h = CVPixelBufferGetHeight(img);
    uint64_t s = 1469598103934665603ull;
    if (y) for (size_t r = 0; r < h; r += 4) for (size_t c = 0; c < w; c += 4) { s ^= y[r * stride + c]; s *= 1099511628211ull; }
    CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    return s;
}

static void record(Outs *o, int idx, OSStatus st, VTDecodeInfoFlags flags, CVImageBufferRef img, CMTime pts, CMTime dur) {
    pthread_mutex_lock(&o->mu);
    OutRec *r = &o->r[o->n++];
    memset(r, 0, sizeof *r);
    r->idx = idx; r->st = st; r->flags = flags; r->pts = pts; r->dur = dur; r->hasImg = img != NULL;
    pthread_threadid_np(NULL, &r->tid);
    r->seq = ++gSeq;
    if (img) { r->sum = luma_sum(img); r->fmt = CVPixelBufferGetPixelFormatType(img); r->w = (int)CVPixelBufferGetWidth(img); r->h = (int)CVPixelBufferGetHeight(img); }
    pthread_mutex_unlock(&o->mu);
}
static void dec_cb(void *refcon, void *frameRefcon, OSStatus st, VTDecodeInfoFlags flags, CVImageBufferRef img, CMTime pts, CMTime dur) {
    record((Outs *)refcon, (int)(intptr_t)frameRefcon, st, flags, img, pts, dur);
}
static Outs *outs_new(void) { Outs *o = calloc(1, sizeof(Outs)); pthread_mutex_init(&o->mu, NULL); return o; }

static VTDecompressionSessionRef session(CMFormatDescriptionRef fmt, Outs *o, NSDictionary *spec, NSDictionary *attrs, OSStatus *stOut) {
    VTDecompressionOutputCallbackRecord cb = { dec_cb, o };
    VTDecompressionSessionRef s = NULL;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, (__bridge CFDictionaryRef)attrs, o ? &cb : NULL, &s);
    if (stOut) *stOut = st;
    return s;
}

static int frame_no(CMTime pts) { return (int)(pts.value / 1001); }

// ---------- B: order / threads ----------
static void order_run(const char *label, EncOut *e, VTDecodeFrameFlags flags, NSDictionary *spec) {
    Outs *o = outs_new();
    OSStatus st;
    VTDecompressionSessionRef s = session(e->fmt, o, spec, nil, &st);
    if (!s) { printf("  %s: create failed %d\n", label, (int)st); free(o); return; }
    uint64_t me; pthread_threadid_np(NULL, &me);
    int beforeReturn = 0, asyncInfo = 0, maxInFlight = 0;
    double t0 = now_ms();
    for (int i = 0; i < e->n; i++) {
        CMSampleBufferRef sb = sample_from(&e->s[i], e->fmt);
        int n0 = o->n;
        VTDecodeInfoFlags info = 0;
        st = VTDecompressionSessionDecodeFrame(s, sb, flags, (void *)(intptr_t)i, &info);
        if (o->n > n0) beforeReturn++;
        if (info & kVTDecodeInfo_Asynchronous) asyncInfo++;
        CFNumberRef nf = NULL;
        if (VTSessionCopyProperty(s, kVTDecompressionPropertyKey_NumberOfFramesBeingDecoded, NULL, &nf) == noErr && nf) {
            int v = 0; CFNumberGetValue(nf, kCFNumberIntType, &v); if (v > maxInFlight) maxInFlight = v; CFRelease(nf);
        }
        CFRelease(sb);
        if (st != noErr) printf("  %s: DecodeFrame %d -> %d\n", label, i, (int)st);
    }
    int beforeFinish = o->n;
    st = VTDecompressionSessionFinishDelayedFrames(s);
    int afterFinish = o->n;
    OSStatus wst = VTDecompressionSessionWaitForAsynchronousFrames(s);
    double t1 = now_ms();
    int onCaller = 0, errs = 0, inPtsOrder = 1, inDecodeOrder = 1;
    for (int i = 0; i < o->n; i++) {
        if (o->r[i].tid == me) onCaller++;
        if (o->r[i].st != noErr) errs++;
        if (i && CMTimeCompare(o->r[i].pts, o->r[i - 1].pts) < 0) inPtsOrder = 0;
        if (i && o->r[i].idx < o->r[i - 1].idx) inDecodeOrder = 0;
    }
    printf("  %-34s outputs=%d errs=%d cb-before-DecodeFrame-returned=%d/%d info.Async=%d cb-on-caller-thread=%d/%d\n",
           label, o->n, errs, beforeReturn, e->n, asyncInfo, onCaller, o->n);
    printf("  %-34s output in PTS order=%s, in decode order=%s; outputs before Finish=%d, after Finish(returned %d)=%d, after Wait(returned %d)=%d; max NumberOfFramesBeingDecoded=%d; %.1f ms\n",
           "", inPtsOrder ? "YES" : "no", inDecodeOrder ? "YES" : "no", beforeFinish, (int)st, afterFinish, (int)wst, o->n, maxInFlight, t1 - t0);
    printf("  %-34s display-frame numbers in callback order:", "");
    for (int i = 0; i < o->n && i < 24; i++) printf(" %d", frame_no(o->r[i].pts));
    printf("\n");
    VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
}

// ---------- C: caller-owned memory ----------
typedef struct { int idx; _Atomic int freedSeq; uint64_t freedTid; uint8_t *mem; size_t size; } Blk;
static void blk_free(void *refcon, void *mem, size_t size) {
    Blk *b = refcon; b->freedSeq = ++gSeq; pthread_threadid_np(NULL, &b->freedTid);
    memset(mem, 0xAB, size);   // poison: any later read sees garbage
}

static CMSampleBufferRef sample_over(const EncSample *e, CMFormatDescriptionRef fmt, uint8_t *mem, CFAllocatorRef blockAlloc, Blk *blk) {
    CMBlockBufferCustomBlockSource src; memset(&src, 0, sizeof src);
    src.version = kCMBlockBufferCustomBlockSourceVersion; src.FreeBlock = blk_free; src.refCon = blk;
    CMBlockBufferRef bb = NULL;
    OSStatus st = CMBlockBufferCreateWithMemoryBlock(NULL, mem, e->size, blockAlloc, blk ? &src : NULL, 0, e->size, 0, &bb);
    if (st != noErr) { printf("  CMBlockBufferCreateWithMemoryBlock -> %d\n", (int)st); return NULL; }
    CMSampleTimingInfo t = { e->dur, e->pts, e->dts };
    size_t sz = e->size;
    CMSampleBufferRef sb = NULL;
    CMSampleBufferCreateReady(NULL, bb, fmt, 1, 1, &t, 1, &sz, &sb);
    CFRelease(bb);
    if (sb && !e->sync) CFDictionarySetValue((CFMutableDictionaryRef)CFArrayGetValueAtIndex(CMSampleBufferGetSampleAttachmentsArray(sb, true), 0), kCMSampleAttachmentKey_NotSync, kCFBooleanTrue);
    return sb;
}

static void baseline(EncOut *e, uint64_t *sums, NSDictionary *spec) {
    Outs *o = outs_new();
    VTDecompressionSessionRef s = session(e->fmt, o, spec, nil, NULL);
    for (int i = 0; i < e->n; i++) { CMSampleBufferRef sb = sample_from(&e->s[i], e->fmt); VTDecompressionSessionDecodeFrame(s, sb, 0, (void *)(intptr_t)i, NULL); CFRelease(sb); }
    VTDecompressionSessionWaitForAsynchronousFrames(s);
    for (int i = 0; i < o->n; i++) if (o->r[i].st == noErr && o->r[i].idx < e->n) sums[o->r[i].idx] = o->r[i].sum;
    VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
}

static void lifetime_run(const char *label, EncOut *e, VTDecodeFrameFlags flags, int useNullAllocator, const uint64_t *base, NSDictionary *spec) {
    Outs *o = outs_new();
    VTDecompressionSessionRef s = session(e->fmt, o, spec, nil, NULL);
    Blk *blk = calloc((size_t)e->n, sizeof(Blk));
    int *afterRelease = calloc((size_t)e->n, sizeof(int));
    uint64_t me; pthread_threadid_np(NULL, &me);
    for (int i = 0; i < e->n; i++) {
        blk[i].idx = i; blk[i].size = e->s[i].size; blk[i].mem = malloc(e->s[i].size);
        memcpy(blk[i].mem, e->s[i].data, e->s[i].size);
        CMSampleBufferRef sb = sample_over(&e->s[i], e->fmt, blk[i].mem, useNullAllocator ? kCFAllocatorNull : NULL, useNullAllocator ? NULL : &blk[i]);
        OSStatus st = VTDecompressionSessionDecodeFrame(s, sb, flags, (void *)(intptr_t)i, NULL);
        if (st != noErr) printf("  %s: DecodeFrame %d -> %d\n", label, i, (int)st);
        CFRelease(sb);                       // our last reference
        afterRelease[i] = ++gSeq;
        if (useNullAllocator) memset(blk[i].mem, 0xAB, blk[i].size);   // caller "frees"/reuses its memory right after the call returns
    }
    VTDecompressionSessionWaitForAsynchronousFrames(s);
    int errs = 0, mismatch = 0, match = 0;
    int *cbSeq = calloc((size_t)e->n, sizeof(int));
    for (int i = 0; i < o->n; i++) {
        OutRec *r = &o->r[i];
        if (r->st != noErr) { errs++; continue; }
        cbSeq[r->idx] = r->seq;
        if (r->sum == base[r->idx]) match++; else mismatch++;
    }
    printf("  %-40s outputs=%d errs=%d pixel-identical-to-baseline=%d differing=%d\n", label, o->n, errs, match, mismatch);
    if (!useNullAllocator) {
        int atOurRelease = 0, heldPastReturn = 0, beforeOwnCb = 0, afterOwnCb = 0, onCaller = 0, never = 0, freedWhileStillDecoding = 0;
        for (int i = 0; i < e->n; i++) {
            int f = blk[i].freedSeq;
            if (!f) { never++; continue; }
            if (blk[i].freedTid == me) onCaller++;
            if (cbSeq[i] && f < cbSeq[i]) freedWhileStillDecoding++;   // memory gone before this frame's output callback ran
            if (f < afterRelease[i]) atOurRelease++; else { heldPastReturn++; if (cbSeq[i] && f < cbSeq[i]) beforeOwnCb++; else afterOwnCb++; }
        }
        printf("  %-40s FreeBlock: at our CFRelease (VT kept no reference)=%d, VT held it past DecodeFrame return=%d (freed before that frame's output=%d, after=%d), not yet freed after Wait=%d, FreeBlock on caller thread=%d/%d\n",
               "", atOurRelease, heldPastReturn, beforeOwnCb, afterOwnCb, never, onCaller, e->n);
        printf("  %-40s frames whose block was freed (and poisoned) BEFORE their own output callback ran: %d/%d\n", "", freedWhileStillDecoding, e->n);
    }
    VTDecompressionSessionInvalidate(s); CFRelease(s);
    if (!useNullAllocator) { int never = 0; for (int i = 0; i < e->n; i++) if (!blk[i].freedSeq) never++; printf("  %-40s not freed after Invalidate+CFRelease(session)=%d\n", "", never); }
    for (int i = 0; i < e->n; i++) free(blk[i].mem);
    free(blk); free(afterRelease); free(cbSeq); free(o);
}

// ---------- helpers for single-shot tests ----------
static void show_out(const char *label, Outs *o, int from) {
    if (o->n == from) { printf("  %-46s (no callback)\n", label); return; }
    for (int i = from; i < o->n; i++) {
        OutRec *r = &o->r[i]; char c[5];
        printf("  %-46s cb: status=%d infoFlags=0x%x image=%s%s pts=%lld/%d dur=%lld/%d\n", label, (int)r->st, (unsigned)r->flags,
               r->hasImg ? "yes " : "NULL", r->hasImg ? fcc(r->fmt, c) : "", r->pts.value, r->pts.timescale, r->dur.value, r->dur.timescale);
    }
}

int main(void) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IOLBF, 0);
        printf("p2_decode_api: macOS %s\n", [[[NSProcessInfo processInfo] operatingSystemVersionString] UTF8String]);
        NSDictionary *swSpec = @{ (id)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder : @NO };

        // ---------- A ----------
        EncOut h264, hevc, small;
        OSStatus st = encode_stream(kCMVideoCodecType_H264, 1280, 720, 30, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, bframe_props(kCMVideoCodecType_H264), &h264);
        printf("\n[A] H.264 stream: status %d, %d samples. decode order as display-frame numbers (K = sync, d = droppable):\n   ", (int)st, h264.n);
        int reordered = 0;
        for (int i = 0; i < h264.n; i++) {
            printf(" %d%s%s", frame_no(h264.s[i].pts), h264.s[i].sync ? "K" : "", h264.s[i].isDependedOn == 0 ? "d" : "");
            if (i && CMTimeCompare(h264.s[i].pts, h264.s[i - 1].pts) < 0) reordered = 1;
        }
        printf("\n    stream has frame reordering: %s; first sample size %zu bytes\n", reordered ? "YES" : "no", h264.s[0].size);
        st = encode_stream(kCMVideoCodecType_HEVC, 1280, 720, 30, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, bframe_props(kCMVideoCodecType_HEVC), &hevc);
        reordered = 0;
        for (int i = 1; i < hevc.n; i++) if (CMTimeCompare(hevc.s[i].pts, hevc.s[i - 1].pts) < 0) reordered = 1;
        printf("    HEVC stream: status %d, %d samples, reordering: %s\n", (int)st, hevc.n, reordered ? "YES" : "no");
        encode_stream(kCMVideoCodecType_H264, 640, 360, 4, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, bframe_props(kCMVideoCodecType_H264), &small);

        // ---------- B ----------
        printf("\n[B] output order and threads (30 frames)\n");
        order_run("h264 hw flags=0", &h264, 0, nil);
        order_run("h264 hw Async", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, nil);
        order_run("h264 hw Async|Temporal", &h264, kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing, nil);
        order_run("h264 hw Temporal only", &h264, kVTDecodeFrame_EnableTemporalProcessing, nil);
        order_run("h264 sw flags=0", &h264, 0, swSpec);
        order_run("h264 sw Async", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, swSpec);
        order_run("h264 sw Async|Temporal", &h264, kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing, swSpec);
        order_run("hevc hw flags=0", &hevc, 0, nil);
        order_run("hevc hw Async", &hevc, kVTDecodeFrame_EnableAsynchronousDecompression, nil);
        order_run("hevc hw Async|Temporal", &hevc, kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing, nil);

        // ---------- C ----------
        printf("\n[C] CMBlockBuffer over caller-owned memory\n");
        uint64_t *base = calloc((size_t)h264.n, sizeof(uint64_t)), *baseSw = calloc((size_t)h264.n, sizeof(uint64_t));
        baseline(&h264, base, nil);
        baseline(&h264, baseSw, swSpec);
        lifetime_run("hw sync, custom FreeBlock", &h264, 0, 0, base, nil);
        lifetime_run("hw async, custom FreeBlock", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, 0, base, nil);
        lifetime_run("hw async|temporal, custom FreeBlock", &h264, kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing, 0, base, nil);
        lifetime_run("sw sync, custom FreeBlock", &h264, 0, 0, baseSw, swSpec);
        lifetime_run("sw async, custom FreeBlock", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, 0, baseSw, swSpec);
        lifetime_run("hw sync, kCFAllocatorNull + overwrite", &h264, 0, 1, base, nil);
        lifetime_run("hw async, kCFAllocatorNull + overwrite", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, 1, base, nil);
        lifetime_run("sw sync, kCFAllocatorNull + overwrite", &h264, 0, 1, baseSw, swSpec);
        lifetime_run("sw async, kCFAllocatorNull + overwrite", &h264, kVTDecodeFrame_EnableAsynchronousDecompression, 1, baseSw, swSpec);

        // ---------- D ----------
        printf("\n[D] black buffer, format acceptance, output buffer shape\n");
        {
            Outs *o = outs_new();
            VTDecompressionSessionRef s = session(h264.fmt, o, nil, nil, &st);
            CVPixelBufferRef black = NULL; char c[5];
            st = VTDecompressionSessionCopyBlackPixelBuffer(s, &black);
            printf("  CopyBlackPixelBuffer before any decode -> %d", (int)st);
            if (black) { printf("  %zux%zu '%s' IOSurface=%s", CVPixelBufferGetWidth(black), CVPixelBufferGetHeight(black), fcc(CVPixelBufferGetPixelFormatType(black), c), CVPixelBufferGetIOSurface(black) ? "yes" : "no"); CVPixelBufferRelease(black); }
            printf("\n");
            CMSampleBufferRef sb = sample_from(&h264.s[0], h264.fmt);
            __block CVImageBufferRef kept = NULL;
            // output-buffer shape needs the image itself: use a second, handler-style session
            VTDecompressionSessionRef hs = session(h264.fmt, NULL, nil, nil, &st);
            st = VTDecompressionSessionDecodeFrameWithOutputHandler(hs, sb, 0, NULL, ^(OSStatus status, VTDecodeInfoFlags f, CVImageBufferRef img, CMTime pts, CMTime dur) {
                if (img) kept = CVPixelBufferRetain(img);
            });
            printf("  handler-style session (NULL callback record): DecodeFrameWithOutputHandler -> %d\n", (int)st);
            if (kept) {
                CGRect cr = CVImageBufferGetCleanRect(kept); CGSize ds = CVImageBufferGetDisplaySize(kept);
                printf("  output with NULL destination attributes: '%s' %zux%zu planes=%zu IOSurface=%s cleanRect=%.0fx%.0f@%.0f,%.0f displaySize=%.0fx%.0f bytesPerRow[0]=%zu\n",
                       fcc(CVPixelBufferGetPixelFormatType(kept), c), CVPixelBufferGetWidth(kept), CVPixelBufferGetHeight(kept), CVPixelBufferGetPlaneCount(kept),
                       CVPixelBufferGetIOSurface(kept) ? "yes" : "no", cr.size.width, cr.size.height, cr.origin.x, cr.origin.y, ds.width, ds.height, CVPixelBufferGetBytesPerRowOfPlane(kept, 0));
                CFDictionaryRef att = CVBufferCopyAttachments(kept, kCVAttachmentMode_ShouldPropagate);
                char b[900]; printf("  propagated attachments: %s\n", att ? cfstr(att, b, sizeof b) : "(none)");
                if (att) CFRelease(att);
                CVPixelBufferRelease(kept);
            }
            st = VTDecompressionSessionDecodeFrame(hs, sb, 0, NULL, NULL);
            printf("  handler-style session: plain DecodeFrame (no handler) -> %d\n", (int)st);
            VTDecompressionSessionInvalidate(hs); CFRelease(hs);
            st = VTDecompressionSessionDecodeFrameWithOutputHandler(s, sb, 0, NULL, ^(OSStatus status, VTDecodeInfoFlags f, CVImageBufferRef img, CMTime pts, CMTime dur) {});
            printf("  callback-style session: DecodeFrameWithOutputHandler -> %d\n", (int)st);
            st = VTDecompressionSessionDecodeFrameWithOptions(s, sb, 0, NULL, (void *)(intptr_t)0, NULL);
            printf("  DecodeFrameWithOptions(frameOptions=NULL) -> %d\n", (int)st);
            CFRelease(sb);
            st = VTDecompressionSessionCopyBlackPixelBuffer(s, &black);
            printf("  CopyBlackPixelBuffer after a decode -> %d", (int)st);
            if (black) { printf("  %zux%zu '%s'", CVPixelBufferGetWidth(black), CVPixelBufferGetHeight(black), fcc(CVPixelBufferGetPixelFormatType(black), c)); CVPixelBufferRelease(black); }
            printf("\n");
            printf("  CanAcceptFormatDescription(same description object) = %d\n", VTDecompressionSessionCanAcceptFormatDescription(s, h264.fmt));
            EncOut again; encode_stream(kCMVideoCodecType_H264, 1280, 720, 2, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, bframe_props(kCMVideoCodecType_H264), &again);
            printf("  CanAcceptFormatDescription(same settings, new encoder instance; CFEqual to first=%d) = %d\n", (int)CFEqual(again.fmt, h264.fmt), VTDecompressionSessionCanAcceptFormatDescription(s, again.fmt));
            printf("  CanAcceptFormatDescription(H.264 640x360) = %d\n", VTDecompressionSessionCanAcceptFormatDescription(s, small.fmt));
            printf("  CanAcceptFormatDescription(HEVC 1280x720) = %d\n", VTDecompressionSessionCanAcceptFormatDescription(s, hevc.fmt));
            // what if the caller ignores the answer?
            int n0 = o->n;
            sb = sample_from(&small.s[0], small.fmt);
            st = VTDecompressionSessionDecodeFrame(s, sb, 0, (void *)(intptr_t)0, NULL);
            printf("  DecodeFrame with the 640x360 description on the 1280x720 session -> %d\n", (int)st);
            show_out("    ", o, n0); CFRelease(sb);
            n0 = o->n;
            sb = sample_from(&hevc.s[0], hevc.fmt);
            st = VTDecompressionSessionDecodeFrame(s, sb, 0, (void *)(intptr_t)0, NULL);
            printf("  DecodeFrame with the HEVC description on the H.264 session -> %d\n", (int)st);
            show_out("    ", o, n0); CFRelease(sb);
            encout_free(&again);
            VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
        }
        {   // destination attributes: ask for formats the decoder does not produce natively
            uint32_t want[] = { kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8Planar, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange };
            for (int k = 0; k < 4; k++) {
                Outs *o = outs_new(); char c[5], c2[5];
                VTDecompressionSessionRef s = session(h264.fmt, o, nil, @{ (id)kCVPixelBufferPixelFormatTypeKey : @(want[k]) }, &st);
                if (!s) { printf("  destination '%s': create -> %d\n", fcc(want[k], c), (int)st); free(o); continue; }
                CMSampleBufferRef sb = sample_from(&h264.s[0], h264.fmt);
                double t0 = now_ms();
                for (int i = 0; i < 1; i++) VTDecompressionSessionDecodeFrame(s, sb, 0, NULL, NULL);
                double t1 = now_ms();
                CFBooleanRef shared = NULL; VTSessionCopyProperty(s, kVTDecompressionPropertyKey_PixelBufferPoolIsShared, NULL, &shared);
                printf("  destination '%s': create 0, output '%s' status=%d, PixelBufferPoolIsShared=%s, first decode %.1f ms\n", fcc(want[k], c),
                       o->n ? fcc(o->r[0].fmt, c2) : "-", o->n ? (int)o->r[0].st : -1, shared ? (CFBooleanGetValue(shared) ? "true" : "false") : "?", t1 - t0);
                if (shared) CFRelease(shared);
                CFRelease(sb); VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
            }
        }

        // ---------- E: multi-sample buffer ----------
        printf("\n[E] one CMSampleBuffer holding 3 access units\n");
        {
            Outs *o = outs_new();
            VTDecompressionSessionRef s = session(h264.fmt, o, nil, nil, &st);
            size_t total = 0, sizes[3]; CMSampleTimingInfo t[3];
            for (int i = 0; i < 3; i++) { sizes[i] = h264.s[i].size; total += sizes[i]; t[i] = (CMSampleTimingInfo){ h264.s[i].dur, h264.s[i].pts, h264.s[i].dts }; }
            CMBlockBufferRef bb = NULL;
            CMBlockBufferCreateWithMemoryBlock(NULL, NULL, total, NULL, NULL, 0, total, kCMBlockBufferAssureMemoryNowFlag, &bb);
            size_t off = 0;
            for (int i = 0; i < 3; i++) { CMBlockBufferReplaceDataBytes(h264.s[i].data, bb, off, sizes[i]); off += sizes[i]; }
            CMSampleBufferRef sb = NULL;
            st = CMSampleBufferCreateReady(NULL, bb, h264.fmt, 3, 3, t, 3, sizes, &sb);
            printf("  CMSampleBufferCreateReady(numSamples=3) -> %d\n", (int)st);
            st = VTDecompressionSessionDecodeFrame(s, sb, 0, (void *)(intptr_t)77, NULL);
            printf("  DecodeFrame -> %d, callbacks=%d\n", (int)st, o->n);
            for (int i = 0; i < o->n; i++) printf("    callback %d: refcon=%d status=%d display-frame=%d\n", i, o->r[i].idx, (int)o->r[i].st, frame_no(o->r[i].pts));
            CFRelease(sb); CFRelease(bb);
            VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
        }

        // ---------- F: attachments ----------
        printf("\n[F] sample attachments and the DoNotOutputFrame flag (each on the key frame of a fresh session)\n");
        for (int k = 0; k < 7; k++) {
            Outs *o = outs_new();
            VTDecompressionSessionRef s = session(h264.fmt, o, nil, nil, &st);
            CMSampleBufferRef sb = sample_from(&h264.s[0], h264.fmt);
            CFMutableDictionaryRef a = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(CMSampleBufferGetSampleAttachmentsArray(sb, true), 0);
            VTDecodeFrameFlags flags = 0; const char *label = "";
            switch (k) {
                case 0: label = "no attachments"; break;
                case 1: label = "kCMSampleAttachmentKey_DoNotDisplay=true"; CFDictionarySetValue(a, kCMSampleAttachmentKey_DoNotDisplay, kCFBooleanTrue); break;
                case 2: label = "kCMSampleAttachmentKey_DisplayImmediately=true"; CFDictionarySetValue(a, kCMSampleAttachmentKey_DisplayImmediately, kCFBooleanTrue); break;
                case 3: { label = "TrimDurationAtStart=500/30000";
                    CFDictionaryRef d = CMTimeCopyAsDictionary(CMTimeMake(500, 30000), NULL);
                    CMSetAttachment(sb, kCMSampleBufferAttachmentKey_TrimDurationAtStart, d, kCMAttachmentMode_ShouldPropagate); CFRelease(d); break; }
                case 4: label = "SetOutputPresentationTimeStamp(9000/30000)"; CMSampleBufferSetOutputPresentationTimeStamp(sb, CMTimeMake(9000, 30000)); break;
                case 5: label = "flag kVTDecodeFrame_DoNotOutputFrame"; flags = kVTDecodeFrame_DoNotOutputFrame; break;
                case 6: label = "flag kVTDecodeFrame_1xRealTimePlayback"; flags = kVTDecodeFrame_1xRealTimePlayback; break;
            }
            VTDecodeInfoFlags info = 0;
            st = VTDecompressionSessionDecodeFrame(s, sb, flags, NULL, &info);
            VTDecompressionSessionWaitForAsynchronousFrames(s);
            if (st != noErr) printf("  %s: DecodeFrame -> %d\n", label, (int)st);
            show_out(label, o, 0);
            CFRelease(sb); VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
        }

        // ---------- G: errors ----------
        printf("\n[G] error codes (fresh session per case; hw then sw)\n");
        for (int sw = 0; sw < 2; sw++) {
            NSDictionary *spec = sw ? swSpec : nil;
            const char *tag = sw ? "sw" : "hw";
            for (int k = 0; k < 8; k++) {
                Outs *o = outs_new();
                VTDecompressionSessionRef s = session(h264.fmt, o, spec, nil, &st);
                EncSample e = h264.s[0]; uint8_t *tmp = NULL; char label[96]; CMFormatDescriptionRef f = h264.fmt;
                int firstP = 1; while (firstP < h264.n && h264.s[firstP].sync) firstP++;
                switch (k) {
                    case 0: snprintf(label, sizeof label, "%s key frame, payload bytes randomised after NAL header", tag);
                        tmp = malloc(e.size); memcpy(tmp, e.data, e.size);
                        for (size_t i = 5; i < e.size; i++) tmp[i] = (uint8_t)(i * 2654435761u >> 13);
                        e.data = tmp; break;
                    case 1: snprintf(label, sizeof label, "%s key frame truncated to half (length prefix now too long)", tag); e.size /= 2; break;
                    case 2: snprintf(label, sizeof label, "%s NAL length prefix = 0xFFFFFFFF", tag);
                        tmp = malloc(e.size); memcpy(tmp, e.data, e.size); memset(tmp, 0xFF, 4); e.data = tmp; break;
                    case 3: snprintf(label, sizeof label, "%s first sample is a non-key frame (no reference)", tag); e = h264.s[firstP]; break;
                    case 4: snprintf(label, sizeof label, "%s HEVC access unit under the H.264 description", tag); e = hevc.s[0]; break;
                    case 5: snprintf(label, sizeof label, "%s 16 zero bytes", tag);
                        tmp = calloc(1, 16); e.data = tmp; e.size = 16; break;
                    case 6: snprintf(label, sizeof label, "%s DecodeFrame after VTDecompressionSessionInvalidate", tag); VTDecompressionSessionInvalidate(s); break;
                    case 7: snprintf(label, sizeof label, "%s key frame decoded twice (repeat, no error expected)", tag); break;
                }
                CMSampleBufferRef sb = sample_from(&e, f);
                VTDecodeInfoFlags info = 0;
                st = VTDecompressionSessionDecodeFrame(s, sb, 0, NULL, &info);
                if (k == 7) st = VTDecompressionSessionDecodeFrame(s, sb, 0, NULL, &info);
                VTDecompressionSessionWaitForAsynchronousFrames(s);
                printf("  %-62s DecodeFrame=%d infoOut=0x%x", label, (int)st, (unsigned)info);
                if (o->n) printf("  callback status=%d flags=0x%x image=%s\n", (int)o->r[o->n - 1].st, (unsigned)o->r[o->n - 1].flags, o->r[o->n - 1].hasImg ? "yes" : "NULL");
                else printf("  (no callback)\n");
                // is the session still usable afterwards?
                if (k < 6) {
                    int n0 = o->n;
                    CMSampleBufferRef good = sample_from(&h264.s[0], h264.fmt);
                    OSStatus st2 = VTDecompressionSessionDecodeFrame(s, good, 0, NULL, NULL);
                    VTDecompressionSessionWaitForAsynchronousFrames(s);
                    printf("  %-62s then a good key frame on the same session: DecodeFrame=%d callback status=%d\n", "", (int)st2, o->n > n0 ? (int)o->r[o->n - 1].st : -9999);
                    CFRelease(good);
                }
                CFRelease(sb); free(tmp);
                VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
            }
        }
        {
            Outs *o = outs_new();
            VTDecompressionSessionRef s = session(h264.fmt, o, nil, nil, &st);
            printf("  VTSessionSetProperty(unknown key) -> %d\n", (int)VTSessionSetProperty(s, CFSTR("NoSuchPropertyKey"), kCFBooleanTrue));
            printf("  VTSessionSetProperty(NumberOfFramesBeingDecoded, read-only) -> %d\n", (int)VTSessionSetProperty(s, kVTDecompressionPropertyKey_NumberOfFramesBeingDecoded, (__bridge CFNumberRef)@1));
            printf("  VTSessionSetProperty(RealTime, a CFString instead of CFBoolean) -> %d\n", (int)VTSessionSetProperty(s, kVTDecompressionPropertyKey_RealTime, CFSTR("yes")));
            printf("  VTSessionSetProperty(ThreadCount=2) on the hardware decoder -> %d\n", (int)VTSessionSetProperty(s, kVTDecompressionPropertyKey_ThreadCount, (__bridge CFNumberRef)@2));
            printf("  VTSessionSetProperty(OnlyTheseFrames=KeyFrames) -> %d\n", (int)VTSessionSetProperty(s, kVTDecompressionPropertyKey_OnlyTheseFrames, kVTDecompressionProperty_OnlyTheseFrames_KeyFrames));
            for (int i = 0; i < h264.n; i++) { CMSampleBufferRef sb = sample_from(&h264.s[i], h264.fmt); VTDecompressionSessionDecodeFrame(s, sb, 0, (void *)(intptr_t)i, NULL); CFRelease(sb); }
            VTDecompressionSessionWaitForAsynchronousFrames(s);
            int img = 0, dropped = 0, errs = 0;
            for (int i = 0; i < o->n; i++) { if (o->r[i].hasImg) img++; if (o->r[i].flags & kVTDecodeInfo_FrameDropped) dropped++; if (o->r[i].st) errs++; }
            printf("  with OnlyTheseFrames=KeyFrames: %d samples in, callbacks=%d, with image=%d, FrameDropped flag=%d, error status=%d\n", h264.n, o->n, img, dropped, errs);
            VTDecompressionSessionInvalidate(s); CFRelease(s); free(o);
        }
        {
            Outs *o = outs_new();
            st = -1;
            NSDictionary *both = @{ (id)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder : @YES };
            CMVideoFormatDescriptionRef mp4v = NULL;
            CMVideoFormatDescriptionCreate(NULL, kCMVideoCodecType_MPEG4Video, 640, 480, NULL, &mp4v);
            VTDecompressionSessionRef s = session(mp4v, o, both, nil, &st);
            printf("  Create('mp4v', RequireHardware) -> %d\n", (int)st);
            if (s) { VTDecompressionSessionInvalidate(s); CFRelease(s); }
            CMVideoFormatDescriptionRef vp8 = NULL;
            CMVideoFormatDescriptionCreate(NULL, 'vp08', 640, 480, NULL, &vp8);
            s = session(vp8, o, nil, nil, &st);
            printf("  Create('vp08') -> %d\n", (int)st);
            if (s) { VTDecompressionSessionInvalidate(s); CFRelease(s); }
            CMVideoFormatDescriptionRef bare = NULL;
            CMVideoFormatDescriptionCreate(NULL, kCMVideoCodecType_H264, 1280, 720, NULL, &bare);
            s = session(bare, o, nil, nil, &st);
            printf("  Create('avc1' with no avcC extension) -> %d\n", (int)st);
            if (s) { VTDecompressionSessionInvalidate(s); CFRelease(s); }
            CFRelease(mp4v); CFRelease(vp8); CFRelease(bare); free(o);
        }
        encout_free(&h264); encout_free(&hevc); encout_free(&small);
    }
    return 0;
}
