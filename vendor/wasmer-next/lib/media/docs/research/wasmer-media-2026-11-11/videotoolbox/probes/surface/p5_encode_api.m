// p5_encode_api: VTCompressionSession function semantics that the headers leave open.
//  A  PrepareToEncodeFrames, GetPixelBufferPool (with and without source attributes)
//  B  output timing: callback thread, pending frames, CompleteFrames(untilPTS), frame delay with/without reordering
//  C  shape of the output CMSampleBuffer (framing, parameter sets, avcC/hvcC atoms, attachments)
//  D  inputs: non-increasing PTS, wrong size, BGRA, caller-memory buffers, ForceKeyFrame, property change mid-stream
//  E  multi-pass calls (BeginPass / EndPass / GetTimeRangesForNextPass) and VTFrameSilo
#import "vt_common.h"

typedef struct { int n; int order[256]; int64_t pts[256], dts[256]; int32_t ptsScale[256]; int sync[256]; size_t size[256]; uint64_t tid[256]; OSStatus st[256]; VTEncodeInfoFlags fl[256];
                 CMSampleBufferRef first; pthread_mutex_t mu; } Rec;

static void rec_cb(void *refcon, void *frameRefcon, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sb) {
    Rec *r = refcon;
    pthread_mutex_lock(&r->mu);
    int i = r->n++;
    r->order[i] = (int)(intptr_t)frameRefcon; r->st[i] = status; r->fl[i] = flags;
    pthread_threadid_np(NULL, &r->tid[i]);
    if (sb) {
        r->pts[i] = CMSampleBufferGetPresentationTimeStamp(sb).value; r->dts[i] = CMSampleBufferGetDecodeTimeStamp(sb).value;
        r->ptsScale[i] = CMSampleBufferGetPresentationTimeStamp(sb).timescale;
        r->size[i] = CMSampleBufferGetTotalSampleSize(sb);
        CFArrayRef a = CMSampleBufferGetSampleAttachmentsArray(sb, false);
        r->sync[i] = !(a && CFArrayGetCount(a) && CFDictionaryGetValue(CFArrayGetValueAtIndex(a, 0), kCMSampleAttachmentKey_NotSync) == kCFBooleanTrue);
        if (!r->first) r->first = (CMSampleBufferRef)CFRetain(sb);
    }
    pthread_mutex_unlock(&r->mu);
}
static Rec *rec_new(void) { Rec *r = calloc(1, sizeof(Rec)); pthread_mutex_init(&r->mu, NULL); return r; }

static VTCompressionSessionRef enc(CMVideoCodecType codec, int w, int h, NSDictionary *spec, NSDictionary *srcAttrs, Rec *r, NSDictionary *props, OSStatus *stOut) {
    VTCompressionSessionRef s = NULL;
    OSStatus st = VTCompressionSessionCreate(NULL, w, h, codec, (__bridge CFDictionaryRef)spec, (__bridge CFDictionaryRef)srcAttrs, NULL, r ? rec_cb : NULL, r, &s);
    if (stOut) *stOut = st;
    if (s) for (NSString *k in props) { OSStatus ps = VTSessionSetProperty(s, (__bridge CFStringRef)k, (__bridge CFTypeRef)props[k]); if (ps) printf("    (set %s -> %d)\n", k.UTF8String, (int)ps); }
    return s;
}
static OSStatus push(VTCompressionSessionRef s, int i, int w, int h, NSDictionary *frameProps) {
    CVPixelBufferRef pb = make_frame(w, h, i, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    OSStatus st = VTCompressionSessionEncodeFrame(s, pb, CMTimeMake(1001 * i, 30000), CMTimeMake(1001, 30000), (__bridge CFDictionaryRef)frameProps, (void *)(intptr_t)i, NULL);
    CVPixelBufferRelease(pb);
    return st;
}
static int pending(VTCompressionSessionRef s) {
    CFNumberRef n = NULL; int v = -1;
    if (VTSessionCopyProperty(s, kVTCompressionPropertyKey_NumberOfPendingFrames, NULL, &n) == noErr && n) { CFNumberGetValue(n, kCFNumberIntType, &v); CFRelease(n); }
    return v;
}

static void timing_run(const char *label, CMVideoCodecType codec, NSDictionary *spec, NSDictionary *props) {
    Rec *r = rec_new(); OSStatus st;
    VTCompressionSessionRef s = enc(codec, 1280, 720, spec, nil, r, props, &st);
    if (!s) { printf("  %-34s create -> %d\n", label, (int)st); free(r); return; }
    uint64_t me; pthread_threadid_np(NULL, &me);
    int firstOutAfter = -1, maxPending = 0, duringCall = 0;
    for (int i = 0; i < 24; i++) {
        int n0 = r->n;
        st = push(s, i, 1280, 720, nil);
        if (r->n > n0) duringCall++;
        usleep(15000);                                   // give an asynchronous encoder time to emit
        if (firstOutAfter < 0 && r->n > 0) firstOutAfter = i + 1;
        int p = pending(s); if (p > maxPending) maxPending = p;
    }
    int beforePartial = r->n;
    st = VTCompressionSessionCompleteFrames(s, CMTimeMake(1001 * 12, 30000));   // "up to and including" frame 12
    int afterPartial = r->n; int64_t maxPts = -1; for (int i = 0; i < r->n; i++) if (r->pts[i] > maxPts) maxPts = r->pts[i];
    OSStatus st2 = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    int onCaller = 0, reorder = 0, errs = 0;
    for (int i = 0; i < r->n; i++) { if (r->tid[i] == me) onCaller++; if (i && r->pts[i] < r->pts[i - 1]) reorder = 1; if (r->st[i]) errs++; }
    char id[128] = "?"; CFStringRef eid = NULL;
    if (VTSessionCopyProperty(s, kVTCompressionPropertyKey_EncoderID, NULL, &eid) == noErr && eid) { cfstr(eid, id, sizeof id); CFRelease(eid); }
    printf("  %-34s encoder=%s\n", label, id);
    printf("  %-34s first output after %d frames in; outputs during an EncodeFrame call=%d/24; max NumberOfPendingFrames=%d; outputs before CompleteFrames=%d;\n", "", firstOutAfter, duringCall, maxPending, beforePartial);
    printf("  %-34s CompleteFrames(until frame 12) -> %d: outputs=%d (highest display frame emitted=%lld); CompleteFrames(invalid) -> %d: outputs=%d; errors=%d; callback on caller thread=%d/%d; output reordered=%s\n",
           "", (int)st, afterPartial, (long long)(maxPts / 1001), (int)st2, r->n, errs, onCaller, r->n, reorder ? "YES" : "no");
    printf("  %-34s emit order (display frame numbers, K = sync):", "");
    for (int i = 0; i < r->n && i < 24; i++) printf(" %lld%s", (long long)(r->pts[i] / 1001), r->sync[i] ? "K" : "");
    printf("\n");
    printf("  %-34s raw output PTS (value/timescale) for the first 4 callbacks, with the frame refcon:", "");
    for (int i = 0; i < r->n && i < 4; i++) printf(" [refcon %d: %lld/%d]", r->order[i], (long long)r->pts[i], r->ptsScale[i]);
    printf("  (submitted PTS = refcon*1001/30000)\n");
    int dropped = 0, nullSb = 0; for (int i = 0; i < r->n; i++) { if (r->fl[i] & kVTEncodeInfo_FrameDropped) dropped++; if (r->ptsScale[i] == 0) nullSb++; }
    printf("  %-34s callbacks with kVTEncodeInfo_FrameDropped=%d, callbacks with a NULL sample buffer=%d (refcons:", "", dropped, nullSb);
    for (int i = 0; i < r->n; i++) if (r->ptsScale[i] == 0) printf(" %d[status %d flags 0x%x]", r->order[i], (int)r->st[i], (unsigned)r->fl[i]);
    printf(")\n");
    VTCompressionSessionInvalidate(s); CFRelease(s); if (r->first) CFRelease(r->first); free(r);
}

static void shape(const char *label, CMVideoCodecType codec) {
    Rec *r = rec_new(); OSStatus st;
    VTCompressionSessionRef s = enc(codec, 1280, 720, nil, nil, r, bframe_props(codec), &st);
    for (int i = 0; i < 6; i++) push(s, i, 1280, 720, nil);
    VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    CMSampleBufferRef sb = r->first;
    printf("  %s: first output sample\n", label);
    if (!sb) { printf("    none\n"); return; }
    CMFormatDescriptionRef f = CMSampleBufferGetFormatDescription(sb);
    CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sb);
    size_t len = CMBlockBufferGetDataLength(bb); uint8_t head[8] = {0};
    CMBlockBufferCopyDataBytes(bb, 0, len < 8 ? len : 8, head);
    uint32_t nalLen = ((uint32_t)head[0] << 24) | (head[1] << 16) | (head[2] << 8) | head[3];
    printf("    data: %zu bytes, contiguous=%d, first 8 bytes %02x %02x %02x %02x %02x %02x %02x %02x -> big-endian length %u then NAL header byte 0x%02x (Annex B start code present: %s)\n",
           len, CMBlockBufferIsRangeContiguous(bb, 0, len), head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7], nalLen, head[4],
           (head[0] == 0 && head[1] == 0 && (head[2] == 1 || (head[2] == 0 && head[3] == 1))) ? "YES" : "no");
    // walk the NAL units of the access unit
    printf("    NAL units:");
    uint8_t *all = malloc(len); CMBlockBufferCopyDataBytes(bb, 0, len, all);
    for (size_t off = 0; off + 4 < len;) {
        uint32_t l = ((uint32_t)all[off] << 24) | (all[off + 1] << 16) | (all[off + 2] << 8) | all[off + 3];
        int type = (codec == kCMVideoCodecType_H264) ? (all[off + 4] & 0x1f) : ((all[off + 4] >> 1) & 0x3f);
        printf(" type%d(%u)", type, l);
        off += 4 + l;
    }
    printf("\n"); free(all);
    size_t count = 0; int nalHdr = 0;
    OSStatus ps = (codec == kCMVideoCodecType_H264) ? CMVideoFormatDescriptionGetH264ParameterSetAtIndex(f, 0, NULL, NULL, &count, &nalHdr)
                                                    : CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(f, 0, NULL, NULL, &count, &nalHdr);
    printf("    format description: parameter sets=%zu (status %d), NALUnitHeaderLength=%d, dimensions=%dx%d\n", count, (int)ps, nalHdr,
           CMVideoFormatDescriptionGetDimensions(f).width, CMVideoFormatDescriptionGetDimensions(f).height);
    NSDictionary *ext = (__bridge NSDictionary *)CMFormatDescriptionGetExtensions(f);
    NSDictionary *atoms = ext[(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms];
    for (NSString *k in atoms) {
        NSData *d = atoms[k];
        if ([d isKindOfClass:[NSData class]]) {
            const uint8_t *b = d.bytes;
            printf("    extension atom '%s': %lu bytes, starts %02x %02x %02x %02x %02x\n", k.UTF8String, (unsigned long)d.length, b[0], b[1], b[2], b[3], b[4]);
        }
    }
    NSMutableArray *keys = [NSMutableArray array];
    for (NSString *k in ext) if (![k isEqual:(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms]) [keys addObject:[NSString stringWithFormat:@"%@=%@", k, [ext[k] isKindOfClass:[NSDictionary class]] ? @"{..}" : ext[k]]];
    printf("    other extensions: %s\n", [[[keys sortedArrayUsingSelector:@selector(compare:)] componentsJoinedByString:@"; "] UTF8String]);
    char b[500]; CFArrayRef a = CMSampleBufferGetSampleAttachmentsArray(sb, false);
    printf("    sample attachments[0]: %s\n", a && CFArrayGetCount(a) ? cfstr(CFArrayGetValueAtIndex(a, 0), b, sizeof b) : "(none)");
    CFDictionaryRef ba = CMCopyDictionaryOfAttachments(NULL, sb, kCMAttachmentMode_ShouldPropagate);
    printf("    buffer-level attachments: %s\n", ba ? cfstr(ba, b, sizeof b) : "(none)");
    if (ba) CFRelease(ba);
    printf("    timing: pts=%lld dts=%lld (timescale 30000) duration=%lld\n", (long long)CMSampleBufferGetPresentationTimeStamp(sb).value,
           (long long)CMSampleBufferGetDecodeTimeStamp(sb).value, (long long)CMSampleBufferGetDuration(sb).value);
    VTCompressionSessionInvalidate(s); CFRelease(s); CFRelease(r->first); free(r);
}

int main(void) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IOLBF, 0);
        printf("p5_encode_api: macOS %s\n", [[[NSProcessInfo processInfo] operatingSystemVersionString] UTF8String]);
        OSStatus st; char c[5];

        printf("\n[A] PrepareToEncodeFrames and GetPixelBufferPool\n");
        {
            Rec *r = rec_new();
            VTCompressionSessionRef s = enc(kCMVideoCodecType_H264, 1280, 720, nil, nil, r, nil, &st);
            CVPixelBufferPoolRef pool = VTCompressionSessionGetPixelBufferPool(s);
            printf("  sourceImageBufferAttributes=NULL: create %d, GetPixelBufferPool before Prepare = %s\n", (int)st, pool ? "a pool" : "NULL");
            double t0 = now_ms(); st = VTCompressionSessionPrepareToEncodeFrames(s);
            printf("  PrepareToEncodeFrames -> %d in %.1f ms; second call -> %d\n", (int)st, now_ms() - t0, (int)VTCompressionSessionPrepareToEncodeFrames(s));
            pool = VTCompressionSessionGetPixelBufferPool(s);
            printf("  GetPixelBufferPool after Prepare = %s\n", pool ? "a pool" : "NULL");
            CFDictionaryRef ea = NULL; VTSessionCopyProperty(s, kVTCompressionPropertyKey_VideoEncoderPixelBufferAttributes, NULL, &ea);
            NSDictionary *nea = CFBridgingRelease(ea);
            id pf = nea[(id)kCVPixelBufferPixelFormatTypeKey];
            NSMutableArray *fl = [NSMutableArray array];
            for (NSNumber *n in ([pf isKindOfClass:[NSArray class]] ? pf : (pf ? @[pf] : @[]))) [fl addObject:@(fcc(n.unsignedIntValue, c))];
            printf("  VideoEncoderPixelBufferAttributes: %lu formats [%s]; other keys: %s\n", (unsigned long)fl.count, [[fl componentsJoinedByString:@","] UTF8String],
                   [[[nea.allKeys sortedArrayUsingSelector:@selector(compare:)] componentsJoinedByString:@","] UTF8String]);
            VTCompressionSessionInvalidate(s); CFRelease(s); free(r);

            r = rec_new();
            NSDictionary *src = @{ (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), (id)kCVPixelBufferWidthKey : @1280, (id)kCVPixelBufferHeightKey : @720 };
            s = enc(kCMVideoCodecType_H264, 1280, 720, nil, src, r, nil, &st);
            pool = VTCompressionSessionGetPixelBufferPool(s);
            printf("  sourceImageBufferAttributes={420v,1280x720}: create %d, GetPixelBufferPool = %s\n", (int)st, pool ? "a pool" : "NULL");
            if (pool) {
                CVPixelBufferRef pb = NULL; CVReturn cr = CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &pb);
                if (pb) { printf("  pool buffer: %d '%s' %zux%zu IOSurface=%s\n", cr, fcc(CVPixelBufferGetPixelFormatType(pb), c), CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), CVPixelBufferGetIOSurface(pb) ? "yes" : "no"); CVPixelBufferRelease(pb); }
                CFBooleanRef shared = NULL; VTSessionCopyProperty(s, kVTCompressionPropertyKey_PixelBufferPoolIsShared, NULL, &shared);
                printf("  PixelBufferPoolIsShared=%s\n", shared ? (CFBooleanGetValue(shared) ? "true" : "false") : "?"); if (shared) CFRelease(shared);
            }
            VTCompressionSessionInvalidate(s); CFRelease(s); free(r);
            r = rec_new();
            src = @{ (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA), (id)kCVPixelBufferWidthKey : @1280, (id)kCVPixelBufferHeightKey : @720 };
            s = enc(kCMVideoCodecType_H264, 1280, 720, nil, src, r, nil, &st);
            pool = VTCompressionSessionGetPixelBufferPool(s);
            CFBooleanRef shared = NULL; if (s) VTSessionCopyProperty(s, kVTCompressionPropertyKey_PixelBufferPoolIsShared, NULL, &shared);
            printf("  sourceImageBufferAttributes={BGRA,1280x720}: create %d, pool=%s, PixelBufferPoolIsShared=%s\n", (int)st, pool ? "a pool" : "NULL", shared ? (CFBooleanGetValue(shared) ? "true" : "false") : "?");
            if (shared) CFRelease(shared);
            if (s) { VTCompressionSessionInvalidate(s); CFRelease(s); } free(r);
        }

        printf("\n[B] output timing (24 frames at 1280x720, 15 ms between submissions)\n");
        NSDictionary *sw = @{ (id)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder : @NO };
        NSDictionary *ll = @{ (id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl : @YES };
        NSDictionary *noB = @{ (id)kVTCompressionPropertyKey_AllowFrameReordering : @NO, (id)kVTCompressionPropertyKey_RealTime : @YES };
        NSDictionary *noBdelay0 = @{ (id)kVTCompressionPropertyKey_AllowFrameReordering : @NO, (id)kVTCompressionPropertyKey_RealTime : @YES, (id)kVTCompressionPropertyKey_MaxFrameDelayCount : @0 };
        timing_run("h264 hw, defaults", kCMVideoCodecType_H264, nil, nil);
        timing_run("h264 hw, reordering off + RealTime", kCMVideoCodecType_H264, nil, noB);
        timing_run("h264 hw, + MaxFrameDelayCount=0", kCMVideoCodecType_H264, nil, noBdelay0);
        timing_run("h264 low-latency rate control", kCMVideoCodecType_H264, ll, @{ (id)kVTCompressionPropertyKey_RealTime : @YES });
        timing_run("h264 sw, defaults", kCMVideoCodecType_H264, sw, nil);
        timing_run("hevc hw, defaults", kCMVideoCodecType_HEVC, nil, nil);
        timing_run("hevc hw, reordering off + RealTime", kCMVideoCodecType_HEVC, nil, noB);

        printf("\n[C] output sample shape\n");
        shape("H.264", kCMVideoCodecType_H264);
        shape("HEVC", kCMVideoCodecType_HEVC);

        printf("\n[D] inputs\n");
        {
            Rec *r = rec_new();
            VTCompressionSessionRef s = enc(kCMVideoCodecType_H264, 1280, 720, nil, nil, r, noB, &st);
            printf("  frame 0 -> %d\n", (int)push(s, 0, 1280, 720, nil));
            printf("  frame 5 -> %d\n", (int)push(s, 5, 1280, 720, nil));
            st = push(s, 5, 1280, 720, nil); printf("  frame 5 again (equal PTS) -> %d\n", (int)st);
            st = push(s, 3, 1280, 720, nil); printf("  frame 3 (PTS going backwards) -> %d\n", (int)st);
            VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            printf("  callbacks:"); for (int i = 0; i < r->n; i++) printf(" [frame %d status %d flags 0x%x size %zu]", r->order[i], (int)r->st[i], (unsigned)r->fl[i], r->size[i]); printf("\n");
            VTCompressionSessionInvalidate(s); CFRelease(s); free(r);
        }
        {
            Rec *r = rec_new();
            VTCompressionSessionRef s = enc(kCMVideoCodecType_H264, 1280, 720, nil, nil, r, noB, &st);
            // 640x360 frame into a 1280x720 session
            CVPixelBufferRef small = make_frame(640, 360, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            st = VTCompressionSessionEncodeFrame(s, small, CMTimeMake(0, 30000), CMTimeMake(1001, 30000), NULL, (void *)0, NULL);
            VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            printf("  640x360 '420v' frame into a 1280x720 session: EncodeFrame -> %d, callback status %d, output dims ", (int)st, r->n ? (int)r->st[0] : -9999);
            if (r->first) { CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(CMSampleBufferGetFormatDescription(r->first)); printf("%dx%d", d.width, d.height); }
            printf("\n"); CVPixelBufferRelease(small);
            // BGRA IOSurface frame
            int n0 = r->n; CVPixelBufferRef bgra = NULL;
            CVPixelBufferCreate(NULL, 1280, 720, kCVPixelFormatType_32BGRA, (__bridge CFDictionaryRef)@{ (id)kCVPixelBufferIOSurfacePropertiesKey : @{} }, &bgra);
            st = VTCompressionSessionEncodeFrame(s, bgra, CMTimeMake(1001, 30000), CMTimeMake(1001, 30000), NULL, (void *)1, NULL);
            VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            printf("  1280x720 'BGRA' frame: EncodeFrame -> %d, callback status %d\n", (int)st, r->n > n0 ? (int)r->st[r->n - 1] : -9999);
            CVPixelBufferRelease(bgra);
            // caller-memory (non-IOSurface) I420 frame
            n0 = r->n;
            size_t ysz = 1280 * 720, csz = 640 * 360; uint8_t *mem = malloc(ysz + 2 * csz); memset(mem, 90, ysz); memset(mem + ysz, 128, 2 * csz);
            void *base[3] = { mem, mem + ysz, mem + ysz + csz }; size_t pw[3] = { 1280, 640, 640 }, ph[3] = { 720, 360, 360 }, bpr[3] = { 1280, 640, 640 };
            CVPixelBufferRef i420 = NULL;
            CVPixelBufferCreateWithPlanarBytes(NULL, 1280, 720, kCVPixelFormatType_420YpCbCr8Planar, NULL, 0, 3, base, pw, ph, bpr, NULL, NULL, NULL, &i420);
            st = VTCompressionSessionEncodeFrame(s, i420, CMTimeMake(2002, 30000), CMTimeMake(1001, 30000), NULL, (void *)2, NULL);
            int emittedBeforeRelease = r->n - n0;
            CFIndex rc = CFGetRetainCount(i420);
            VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            printf("  1280x720 'y420' frame wrapped around malloc memory: EncodeFrame -> %d, callback status %d; retain count right after EncodeFrame=%ld (1 = encoder kept no reference), already emitted=%d\n",
                   (int)st, r->n > n0 ? (int)r->st[r->n - 1] : -9999, (long)rc, emittedBeforeRelease);
            CVPixelBufferRelease(i420); free(mem);
            // ForceKeyFrame + property change mid-stream
            n0 = r->n;
            push(s, 10, 1280, 720, nil); push(s, 11, 1280, 720, nil);
            printf("  set AverageBitRate=500000 mid-stream -> %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (__bridge CFNumberRef)@500000));
            printf("  set ProfileLevel=Baseline mid-stream -> %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Baseline_AutoLevel));
            printf("  set AllowFrameReordering=true mid-stream -> %d\n", (int)VTSessionSetProperty(s, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanTrue));
            push(s, 12, 1280, 720, @{ (id)kVTEncodeFrameOptionKey_ForceKeyFrame : @YES });
            push(s, 13, 1280, 720, nil);
            VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            printf("  frames 10,11,12(ForceKeyFrame),13 -> sync flags:");
            for (int i = n0; i < r->n; i++) printf(" %d:%s(status %d)", r->order[i], r->sync[i] ? "K" : "-", (int)r->st[i]);
            printf("\n");
            st = VTCompressionSessionEncodeFrameWithOutputHandler(s, i420 ? make_frame(1280, 720, 20, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) : NULL, CMTimeMake(1001 * 20, 30000), kCMTimeInvalid, NULL, NULL,
                                                                  ^(OSStatus status, VTEncodeInfoFlags f, CMSampleBufferRef sb) {});
            printf("  callback-style session: EncodeFrameWithOutputHandler -> %d\n", (int)st);
            VTCompressionSessionInvalidate(s);
            st = push(s, 30, 1280, 720, nil);
            printf("  EncodeFrame after Invalidate -> %d\n", (int)st);
            CFRelease(s); if (r->first) CFRelease(r->first); free(r);
        }
        {
            OSStatus cst;
            VTCompressionSessionRef s = enc(kCMVideoCodecType_H264, 1281, 721, nil, nil, NULL, nil, &cst);
            printf("  create 1281x721 H.264 (handler-style) -> %d", (int)cst);
            if (s) {
                __block int32_t ow = 0, oh = 0; __block OSStatus cbst = -9999;
                CVPixelBufferRef pb = make_frame(1282, 722, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
                st = VTCompressionSessionEncodeFrameWithOutputHandler(s, pb, CMTimeMake(0, 30000), kCMTimeInvalid, NULL, NULL, ^(OSStatus status, VTEncodeInfoFlags f, CMSampleBufferRef sb) {
                    cbst = status; if (sb) { CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(CMSampleBufferGetFormatDescription(sb)); ow = d.width; oh = d.height; } });
                VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
                printf("; encode -> %d, callback %d, coded dimensions in output description %dx%d", (int)st, (int)cbst, ow, oh);
                CVPixelBufferRelease(pb); VTCompressionSessionInvalidate(s); CFRelease(s);
            }
            printf("\n");
            int sizes[][2] = { {16, 16}, {64, 64}, {4096, 2304}, {8192, 4320}, {16384, 8640} };
            for (int k = 0; k < 5; k++) for (int cd = 0; cd < 2; cd++) {
                CMVideoCodecType codec = cd ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264;
                s = enc(codec, sizes[k][0], sizes[k][1], nil, nil, NULL, nil, &cst);
                OSStatus pst = s ? VTCompressionSessionPrepareToEncodeFrames(s) : -1;
                printf("  create %s %dx%d -> %d, PrepareToEncodeFrames -> %d\n", cd ? "HEVC" : "H.264", sizes[k][0], sizes[k][1], (int)cst, (int)pst);
                if (s) { VTCompressionSessionInvalidate(s); CFRelease(s); }
            }
        }

        {   // does creation success mean the size can be encoded? one real frame at large sizes
            int sizes[][2] = { {4096, 2304}, {8192, 4320}, {16384, 8640} };
            for (int k = 0; k < 3; k++) for (int cd = 0; cd < 2; cd++) {
                CMVideoCodecType codec = cd ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264;
                OSStatus cst; VTCompressionSessionRef s = enc(codec, sizes[k][0], sizes[k][1], nil, nil, NULL, nil, &cst);
                if (!s) { printf("  one frame %s %dx%d: create -> %d\n", cd ? "HEVC" : "H.264", sizes[k][0], sizes[k][1], (int)cst); continue; }
                CVPixelBufferRef pb = NULL;
                CVPixelBufferCreate(NULL, sizes[k][0], sizes[k][1], kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, (__bridge CFDictionaryRef)@{ (id)kCVPixelBufferIOSurfacePropertiesKey : @{} }, &pb);
                if (!pb) { printf("  one frame %s %dx%d: could not allocate the source buffer\n", cd ? "HEVC" : "H.264", sizes[k][0], sizes[k][1]); VTCompressionSessionInvalidate(s); CFRelease(s); continue; }
                CVPixelBufferLockBaseAddress(pb, 0);
                memset(CVPixelBufferGetBaseAddressOfPlane(pb, 0), 100, CVPixelBufferGetBytesPerRowOfPlane(pb, 0) * CVPixelBufferGetHeightOfPlane(pb, 0));
                memset(CVPixelBufferGetBaseAddressOfPlane(pb, 1), 128, CVPixelBufferGetBytesPerRowOfPlane(pb, 1) * CVPixelBufferGetHeightOfPlane(pb, 1));
                CVPixelBufferUnlockBaseAddress(pb, 0);
                __block OSStatus cbst = -9999; __block int32_t ow = 0, oh = 0; __block size_t bytes = 0;
                double t0 = now_ms();
                OSStatus est = VTCompressionSessionEncodeFrameWithOutputHandler(s, pb, CMTimeMake(0, 30000), kCMTimeInvalid, NULL, NULL, ^(OSStatus status, VTEncodeInfoFlags f, CMSampleBufferRef sb) {
                    cbst = status; if (sb) { CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(CMSampleBufferGetFormatDescription(sb)); ow = d.width; oh = d.height; bytes = CMSampleBufferGetTotalSampleSize(sb); } });
                OSStatus cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
                CFBooleanRef hw = NULL; VTSessionCopyProperty(s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, NULL, &hw);
                printf("  one frame %s %dx%d: EncodeFrame -> %d, CompleteFrames -> %d, callback status %d, output %dx%d %zu bytes, %.0f ms, hardware=%s\n", cd ? "HEVC" : "H.264",
                       sizes[k][0], sizes[k][1], (int)est, (int)cf, (int)cbst, ow, oh, bytes, now_ms() - t0, hw ? (CFBooleanGetValue(hw) ? "true" : "false") : "?");
                if (hw) CFRelease(hw);
                CVPixelBufferRelease(pb); VTCompressionSessionInvalidate(s); CFRelease(s);
            }
        }

        printf("\n[E] multi-pass\n");
        {
            Rec *r = rec_new();
            VTCompressionSessionRef s = enc(kCMVideoCodecType_H264, 1280, 720, nil, nil, r, @{ (id)kVTCompressionPropertyKey_RealTime : @NO, (id)kVTCompressionPropertyKey_AverageBitRate : @1000000 }, &st);
            Boolean further = false; CMItemCount cnt = -1; const CMTimeRange *ranges = NULL;
            printf("  without MultiPassStorage: BeginPass -> %d, EndPass -> %d, GetTimeRangesForNextPass -> %d\n",
                   (int)VTCompressionSessionBeginPass(s, 0, NULL), (int)VTCompressionSessionEndPass(s, &further, NULL), (int)VTCompressionSessionGetTimeRangesForNextPass(s, &cnt, &ranges));
            VTCompressionSessionInvalidate(s); CFRelease(s); free(r);

            r = rec_new();
            s = enc(kCMVideoCodecType_H264, 1280, 720, nil, nil, r, @{ (id)kVTCompressionPropertyKey_RealTime : @NO, (id)kVTCompressionPropertyKey_AverageBitRate : @1000000 }, &st);
            VTMultiPassStorageRef mps = NULL;
            CMTimeRange range = CMTimeRangeMake(kCMTimeZero, CMTimeMake(1001 * 20, 30000));
            st = VTMultiPassStorageCreate(NULL, NULL, range, NULL, &mps);
            printf("  VTMultiPassStorageCreate(fileURL NULL) -> %d\n", (int)st);
            OSStatus sp = VTSessionSetProperty(s, kVTCompressionPropertyKey_MultiPassStorage, mps);
            printf("  set MultiPassStorage on the hardware H.264 encoder -> %d\n", (int)sp);
            VTFrameSiloRef silo = NULL;
            printf("  VTFrameSiloCreate(fileURL NULL) -> %d\n", (int)VTFrameSiloCreate(NULL, NULL, range, NULL, &silo));
            if (sp == noErr) {
                for (int pass = 0; pass < 3; pass++) {
                    int n0 = r->n;
                    OSStatus b = VTCompressionSessionBeginPass(s, 0, NULL);
                    for (int i = 0; i < 20; i++) push(s, i, 1280, 720, nil);
                    OSStatus cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
                    double t0 = now_ms(); further = false;
                    OSStatus e = VTCompressionSessionEndPass(s, &further, NULL);
                    size_t bytes = 0; for (int i = n0; i < r->n; i++) bytes += r->size[i];
                    cnt = -1; ranges = NULL;
                    OSStatus g = further ? VTCompressionSessionGetTimeRangesForNextPass(s, &cnt, &ranges) : 1;
                    printf("  pass %d: BeginPass %d, 20 frames, CompleteFrames %d, outputs %d (%zu bytes), EndPass %d in %.1f ms, furtherPassesRequested=%d", pass, (int)b, (int)cf, r->n - n0, bytes, (int)e, now_ms() - t0, further);
                    if (further) { printf(", GetTimeRangesForNextPass %d: %ld range(s)", (int)g, (long)cnt); if (cnt > 0 && ranges) printf(" first [%.3f s, +%.3f s]", CMTimeGetSeconds(ranges[0].start), CMTimeGetSeconds(ranges[0].duration)); }
                    printf("\n");
                    if (!further) break;
                }
            }
            if (silo) CFRelease(silo);
            VTCompressionSessionInvalidate(s); CFRelease(s);
            if (mps) { printf("  VTMultiPassStorageClose -> %d\n", (int)VTMultiPassStorageClose(mps)); CFRelease(mps); }
            if (r->first) CFRelease(r->first);
            free(r);
        }
    }
    return 0;
}
