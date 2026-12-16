// Probe 7: limits and error codes.
// Usage: p7_limits sessions | sizes | errors
#import "vtcommon.h"

typedef struct { const char *name; CMVideoCodecType codec; int kind; bool ll; } Enc;
static Enc ENCS[] = {
    {"h264-hw", 'avc1', ENC_HW, false}, {"h264-sw", 'avc1', ENC_SW, false},
    {"hevc-hw", 'hvc1', ENC_HW, false}, {"hevc-sw", 'hvc1', ENC_SW, false},
    {"h264-ll", 'avc1', ENC_ANY, true}, {"hevc-ll", 'hvc1', ENC_ANY, true},
};
enum { NENC = 6 };
static NSDictionary *spec_for(Enc e) {
    NSMutableDictionary *d = enc_spec((EncKind)e.kind);
    if (e.ll) d[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
    return d;
}
static bool g_count_dropped = false; // sessions test: a rate-control drop is still a working session
static OSStatus first_cb_status(Collector *c, int *nout) {
    OSStatus st = noErr; int n = 0;
    pthread_mutex_lock(&c->mu);
    for (int i = 0; i < c->count; i++) { if (c->recs[i].status != noErr && st == noErr) st = c->recs[i].status; if (c->recs[i].status == noErr && (c->recs[i].bytes || g_count_dropped)) n++; }
    pthread_mutex_unlock(&c->mu);
    if (nout) *nout = n;
    return st;
}

#define CAP 32
static void t_sessions(void) {
    g_count_dropped = true;
    printf("### concurrent sessions, capped at %d per run. Each session: create, PrepareToEncodeFrames, encode 2 frames, CompleteFrames; all kept open; then one more frame on every session.\n", CAP);
    struct { const char *name; int enc[2]; int w, h; } runs[] = {
        {"32 x h264-hw 1920x1080", {0, 0}, 1920, 1080}, {"32 x hevc-hw 1920x1080", {2, 2}, 1920, 1080},
        {"16 x h264-hw + 16 x hevc-hw 1920x1080 interleaved", {0, 2}, 1920, 1080},
        {"32 x h264-ll 1920x1080", {4, 4}, 1920, 1080}, {"32 x hevc-ll 1920x1080", {5, 5}, 1920, 1080},
        {"32 x hevc-hw 3840x2160", {2, 2}, 3840, 2160}, {"32 x h264-hw 3840x2160", {0, 0}, 3840, 2160},
    };
    for (size_t r = 0; r < sizeof runs / sizeof runs[0]; r++) @autoreleasepool {
        FrameRing ring = ring_make(runs[r].w, runs[r].h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 3);
        VTCompressionSessionRef ss[CAP] = {0}; Collector cs[CAP]; int made = 0;
        OSStatus failCreate = noErr, failPrep = noErr, failEnc = noErr, failCb = noErr; int failAt = -1; int hwCount = 0;
        double t0 = now_s();
        for (int i = 0; i < CAP; i++) {
            Enc e = ENCS[runs[r].enc[i & 1]];
            collector_init(&cs[i], false);
            OSStatus st = VTCompressionSessionCreate(NULL, runs[r].w, runs[r].h, e.codec, (CFDictionaryRef)spec_for(e), NULL, NULL, collector_callback, &cs[i], &ss[i]);
            if (st != noErr) { failCreate = st; failAt = i; break; }
            made++;
            VTSessionSetProperty(ss[i], kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@8000000); // the low-latency encoders default to 645 kbit/s and then drop frames
            VTSessionSetProperty(ss[i], kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
            VTSessionSetProperty(ss[i], kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
            st = VTCompressionSessionPrepareToEncodeFrames(ss[i]);
            if (st != noErr) { failPrep = st; failAt = i; break; }
            OSStatus e1 = encode_idx(ss[i], ring_at(&ring, 0), 0, 30, nil, NULL), e2 = encode_idx(ss[i], ring_at(&ring, 1), 1, 30, nil, NULL);
            OSStatus cf = VTCompressionSessionCompleteFrames(ss[i], kCMTimeInvalid);
            int nout; OSStatus cb = first_cb_status(&cs[i], &nout);
            if (e1 != noErr || e2 != noErr || cf != noErr) { failEnc = e1 != noErr ? e1 : e2 != noErr ? e2 : cf; failAt = i; break; }
            if (cb != noErr || nout != 2) { failCb = cb; failAt = i; break; }
            OSStatus ps; id hw = copy_prop(ss[i], kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, &ps);
            if (ps == noErr && [hw boolValue]) hwCount++;
        }
        double t_open = now_s() - t0;
        // every open session encodes one more frame while all the others are alive
        int alive_ok = 0; OSStatus aliveErr = noErr;
        for (int i = 0; i < made && failAt < 0; i++) {
            OSStatus e3 = encode_idx(ss[i], ring_at(&ring, 2), 2, 30, nil, NULL); OSStatus cf = VTCompressionSessionCompleteFrames(ss[i], kCMTimeInvalid);
            int nout; OSStatus cb = first_cb_status(&cs[i], &nout);
            if (e3 == noErr && cf == noErr && cb == noErr && nout == 3) alive_ok++; else if (aliveErr == noErr) aliveErr = e3 != noErr ? e3 : cf != noErr ? cf : cb;
        }
        printf("sessions %-52s opened=%d/%d in %.2f s; UsingHardwareAcceleratedVideoEncoder true on %d; first failure at index %d: create=%s prepare=%s encode=%s callback=%s; all-alive third frame ok on %d (first error %s)\n",
               runs[r].name, made, CAP, t_open, hwCount, failAt, vt_err_name(failCreate), vt_err_name(failPrep), vt_err_name(failEnc), vt_err_name(failCb), alive_ok, vt_err_name(aliveErr));
        for (int i = 0; i < CAP; i++) { if (ss[i]) close_session(ss[i]); }
        for (int i = 0; i < made + (failCreate != noErr ? 1 : 0) && i < CAP; i++) collector_free(&cs[i]);
        ring_free(&ring);
        fflush(stdout);
    }
    g_count_dropped = false;
}

static void t_sizes(void) {
    printf("### frame sizes. create -> prepare -> encode 2 NV12 frames of that size -> CompleteFrames; 'coded' = dimensions in the output format description\n");
    int sizes[][2] = { {0, 0}, {1, 1}, {2, 2}, {16, 16}, {17, 17}, {32, 32}, {64, 64}, {96, 96}, {128, 96}, {176, 144}, {1279, 719}, {1281, 721}, {1920, 1080}, {1920, 1081}, {4096, 2160}, {4096, 2304}, {4096, 4096}, {5120, 2880}, {7680, 4320}, {8192, 4320}, {8192, 8192}, {8194, 4320}, {16384, 8640}, {16384, 16384} };
    for (size_t z = 0; z < sizeof sizes / sizeof sizes[0]; z++) {
        int w = sizes[z][0], h = sizes[z][1];
        CVPixelBufferRef pbs[2] = {NULL, NULL};
        if (w > 0 && h > 0 && (long)w * h <= 16384L * 16384L) for (int i = 0; i < 2; i++) { pbs[i] = make_buffer(w, h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true); if (pbs[i]) fill_frame(pbs[i], i); }
        printf("size %5dx%-5d", w, h);
        for (int k = 0; k < NENC; k++) @autoreleasepool {
            Collector c; collector_init(&c, true);
            VTCompressionSessionRef s = NULL;
            OSStatus st = VTCompressionSessionCreate(NULL, w, h, ENCS[k].codec, (CFDictionaryRef)spec_for(ENCS[k]), NULL, NULL, collector_callback, &c, &s);
            if (st != noErr) { printf(" | %s: create=%s", ENCS[k].name, vt_err_name(st)); collector_free(&c); continue; }
            VTSessionSetProperty(s, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
            VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@(w * h * 4 > 200000 ? w * h * 4 : 200000)); // generous, so that rate control does not drop the second frame
            OSStatus pr = VTCompressionSessionPrepareToEncodeFrames(s);
            bool heavy = ENCS[k].kind == ENC_SW && (long)w * h > 4096L * 2304L; // software at these sizes takes too long for a probe run
            if (pr != noErr || !pbs[0] || heavy) { printf(" | %s: create=ok prepare=%s%s", ENCS[k].name, vt_err_name(pr), heavy ? " (encode not attempted: software, too slow)" : !pbs[0] ? " (no source buffer)" : ""); close_session(s); collector_free(&c); continue; }
            OSStatus e1 = encode_idx(s, pbs[0], 0, 30, nil, NULL), e2 = encode_idx(s, pbs[1], 1, 30, nil, NULL);
            OSStatus cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
            int nout; OSStatus cb = first_cb_status(&c, &nout);
            printf(" | %s: ", ENCS[k].name);
            if (e1 == noErr && e2 == noErr && cf == noErr && cb == noErr && nout == 2) {
                CMFormatDescriptionRef fd = NULL; for (int i = 0; i < c.count; i++) if (c.recs[i].sbuf) { fd = CMSampleBufferGetFormatDescription(c.recs[i].sbuf); break; }
                CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(fd);
                CGRect clean = CMVideoFormatDescriptionGetCleanAperture(fd, true);
                NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(fd);
                printf("ok coded=%dx%d clean=%.0fx%.0f%s", d.width, d.height, clean.size.width, clean.size.height, ext[(id)kCMFormatDescriptionExtension_CleanAperture] ? " (CleanAperture ext present)" : "");
            } else { int ncb = collector_count(&c), ndrop = 0; for (int i = 0; i < ncb; i++) if (c.recs[i].flags & kVTEncodeInfo_FrameDropped) ndrop++;
                printf("prepare=ok encode=%s/%s complete=%s callback=%s outputs=%d (callbacks=%d, with FrameDropped flag=%d)", vt_err_name(e1), vt_err_name(e2), vt_err_name(cf), vt_err_name(cb), nout, ncb, ndrop); }
            close_session(s); collector_free(&c);
        }
        printf("\n"); fflush(stdout);
        for (int i = 0; i < 2; i++) if (pbs[i]) CVPixelBufferRelease(pbs[i]);
    }
}

static void t_errors(void) {
    printf("### status codes for specific misuse and unsupported requests\n");
    const int W = 1280, H = 720;
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 4);
    VTCompressionSessionRef s = NULL; OSStatus st;
    // --- creation ---
    struct { const char *what; CMVideoCodecType codec; NSDictionary *spec; int w, h; } creates[] = {
        {"codec 'av01'", 'av01', nil, W, H}, {"codec 'vp09'", 'vp09', nil, W, H}, {"codec 'vp08'", 'vp08', nil, W, H}, {"codec 'xxxx' (nonsense)", 'xxxx', nil, W, H},
        {"avc1 with unknown EncoderID", 'avc1', @{(id)kVTVideoEncoderSpecification_EncoderID: @"com.example.does.not.exist"}, W, H},
        {"avc1 with the HEVC hardware EncoderID", 'avc1', @{(id)kVTVideoEncoderSpecification_EncoderID: @"com.apple.videotoolbox.videoencoder.ave.hevc"}, W, H},
        {"h263 RequireHardware (no hw encoder listed)", 'h263', enc_spec(ENC_HW), 352, 288},
        {"mp4v default (no encoder listed)", 'mp4v', nil, W, H},
        {"avc1 EncoderID=h264 software + RequireHardware", 'avc1', @{(id)kVTVideoEncoderSpecification_EncoderID: @"com.apple.videotoolbox.videoencoder.h264", (id)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: @YES}, W, H},
        {"avc1 RequiredEncoderGPURegistryID=12345 (bogus)", 'avc1', @{(id)kVTVideoEncoderSpecification_RequiredEncoderGPURegistryID: @12345}, W, H},
        {"avc1 default spec at 5120x2880", 'avc1', nil, 5120, 2880}, {"avc1 RequireHardware at 5120x2880", 'avc1', enc_spec(ENC_HW), 5120, 2880},
        {"avc1 default spec at 4096x4096", 'avc1', nil, 4096, 4096}, {"avc1 default spec at 4098x2160", 'avc1', nil, 4098, 2160}, {"avc1 RequireHardware at 4098x2160", 'avc1', enc_spec(ENC_HW), 4098, 2160},
        {"hvc1 default spec at 16384x8640", 'hvc1', nil, 16384, 8640}, {"hvc1 RequireHardware at 16384x8640", 'hvc1', enc_spec(ENC_HW), 16384, 8640},
        {"hvc1 RequireHardware at 8192x8192", 'hvc1', enc_spec(ENC_HW), 8192, 8192}, {"hvc1 RequireHardware at 8194x8194", 'hvc1', enc_spec(ENC_HW), 8194, 8194},
        {"avc1 default spec at 1x1", 'avc1', nil, 1, 1}, {"avc1 default spec at -16x16", 'avc1', nil, -16, 16},
    };
    for (size_t i = 0; i < sizeof creates / sizeof creates[0]; i++) @autoreleasepool {
        s = NULL; st = VTCompressionSessionCreate(NULL, creates[i].w, creates[i].h, creates[i].codec, (CFDictionaryRef)creates[i].spec, NULL, NULL, NULL, NULL, &s);
        printf("err create: %-52s -> %s", creates[i].what, vt_err_name(st));
        if (s) { printf(" (encoderID=%s)", prop_str(s, kVTCompressionPropertyKey_EncoderID)); close_session(s); }
        printf("\n");
    }
    // --- properties ---
    for (int k = 0; k < 4; k++) @autoreleasepool {
        s = NULL; VTCompressionSessionCreate(NULL, W, H, ENCS[k].codec, (CFDictionaryRef)spec_for(ENCS[k]), NULL, NULL, NULL, NULL, &s);
        printf("err props %-8s: unknown key=%s", ENCS[k].name, vt_err_name(VTSessionSetProperty(s, CFSTR("NoSuchPropertyKey"), kCFBooleanTrue)));
        printf(" ; AverageBitRate=\"abc\" (string)=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, CFSTR("abc"))));
        printf(" ; AverageBitRate=-5=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@(-5))));
        printf(" ; AverageBitRate=0=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@0)));
        printf(" ; AverageBitRate=2e9=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@2000000000)));
        printf(" ; set read-only NumberOfPendingFrames=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_NumberOfPendingFrames, (CFTypeRef)@1)));
        printf(" ; set UsingHardwareAcceleratedVideoEncoder=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, kCFBooleanTrue)));
        printf(" ; ProfileLevel=\"bogus\"=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_ProfileLevel, CFSTR("bogus"))));
        printf(" ; ExpectedFrameRate=-1=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_ExpectedFrameRate, (CFTypeRef)@(-1))));
        printf(" ; DataRateLimits=[1] (odd count)=%s", vt_err_name(VTSessionSetProperty(s, kVTCompressionPropertyKey_DataRateLimits, (CFTypeRef)@[@1])));
        OSStatus a = VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@1000000), b = VTSessionSetProperty(s, kVTCompressionPropertyKey_ConstantBitRate, (CFTypeRef)@1000000);
        printf(" ; AverageBitRate then ConstantBitRate=%s/%s", vt_err_name(a), vt_err_name(b));
        printf("\n");
        close_session(s);
    }
    // --- encode-time ---
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        Collector c; collector_init(&c, false);
        s = NULL; VTCompressionSessionCreate(NULL, W, H, ENCS[k].codec, (CFDictionaryRef)spec_for(ENCS[k]), NULL, NULL, collector_callback, &c, &s);
        VTSessionSetProperty(s, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
        OSStatus ok0 = encode_idx(s, ring_at(&ring, 0), 10, 30, nil, NULL);
        OSStatus same = encode_idx(s, ring_at(&ring, 1), 10, 30, nil, NULL);   // same PTS again
        OSStatus back = encode_idx(s, ring_at(&ring, 2), 5, 30, nil, NULL);    // PTS going backwards
        OSStatus inval = VTCompressionSessionEncodeFrame(s, ring_at(&ring, 3), kCMTimeInvalid, kCMTimeInvalid, NULL, NULL, NULL); // invalid PTS
        OSStatus cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        int nout; OSStatus cb = first_cb_status(&c, &nout);
        printf("err encode %-8s: first=%s ; same PTS again=%s ; earlier PTS=%s ; invalid PTS=%s ; CompleteFrames=%s ; callbacks: outputs=%d of 4 first error=%s", ENCS[k].name, vt_err_name(ok0), vt_err_name(same), vt_err_name(back), vt_err_name(inval), vt_err_name(cf), nout, vt_err_name(cb));
        // wrong-size and exotic-format buffers
        CVPixelBufferRef gray = make_buffer(W, H, kCVPixelFormatType_OneComponent8, true), rgb565 = make_buffer(W, H, kCVPixelFormatType_16LE565, true), argb64 = make_buffer(W, H, kCVPixelFormatType_64ARGB, true);
        OSStatus g = gray ? encode_idx(s, gray, 20, 30, nil, NULL) : -1, r5 = rgb565 ? encode_idx(s, rgb565, 21, 30, nil, NULL) : -1, a64 = argb64 ? encode_idx(s, argb64, 22, 30, nil, NULL) : -1;
        cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        int nout2; cb = first_cb_status(&c, &nout2);
        printf(" ; L008 buffer=%s, RGB565 buffer=%s, 64ARGB buffer=%s -> outputs now %d, first callback error=%s", vt_err_name(g), vt_err_name(r5), vt_err_name(a64), nout2, vt_err_name(cb));
        if (gray) CVPixelBufferRelease(gray); if (rgb565) CVPixelBufferRelease(rgb565); if (argb64) CVPixelBufferRelease(argb64);
        // after invalidation
        VTCompressionSessionInvalidate(s);
        OSStatus afterEnc = encode_idx(s, ring_at(&ring, 0), 100, 30, nil, NULL);
        OSStatus afterSet = VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@1000000);
        OSStatus afterCf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        OSStatus afterPrep = VTCompressionSessionPrepareToEncodeFrames(s);
        printf(" ; after Invalidate: EncodeFrame=%s SetProperty=%s CompleteFrames=%s Prepare=%s\n", vt_err_name(afterEnc), vt_err_name(afterSet), vt_err_name(afterCf), vt_err_name(afterPrep));
        CFRelease(s); collector_free(&c);
    }
    // --- level too low for the picture ---
    for (int k = 0; k < 2; k++) @autoreleasepool {
        Collector c; collector_init(&c, false);
        s = NULL; VTCompressionSessionCreate(NULL, 3840, 2160, 'avc1', (CFDictionaryRef)spec_for(ENCS[k]), NULL, NULL, collector_callback, &c, &s);
        OSStatus ps = VTSessionSetProperty(s, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_3_0);
        OSStatus pr = VTCompressionSessionPrepareToEncodeFrames(s);
        CVPixelBufferRef pb = make_buffer(3840, 2160, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true); fill_frame(pb, 0);
        OSStatus e = encode_idx(s, pb, 0, 30, nil, NULL); OSStatus cf = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        int nout; OSStatus cb = first_cb_status(&c, &nout);
        printf("err level %-8s: 3840x2160 with ProfileLevel=H264_High_3_0: set=%s prepare=%s encode=%s complete=%s callback=%s outputs=%d ProfileLevel now=%s\n", ENCS[k].name, vt_err_name(ps), vt_err_name(pr), vt_err_name(e), vt_err_name(cf), vt_err_name(cb), nout, prop_str(s, kVTCompressionPropertyKey_ProfileLevel));
        CVPixelBufferRelease(pb); close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

int main(int argc, char **argv) {
    const char *t = argc > 1 ? argv[1] : "all";
    if (!strcmp(t, "sessions") || !strcmp(t, "all")) t_sessions();
    if (!strcmp(t, "sizes") || !strcmp(t, "all")) t_sizes();
    if (!strcmp(t, "errors") || !strcmp(t, "all")) t_errors();
    return 0;
}
