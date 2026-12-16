// mkstream.m - produce a test elementary stream with VTCompressionSession (no ffmpeg here).
// usage: mkstream <avc1|hvc1> <width> <height> <fps> <nframes> <bframes 0|1> <kbps> <profile> <color 0|1|2> <keyint> <out.vts> [sw]
//   profile: high | main | baseline | hevcmain | hevcmain10
//   color:   0 = set nothing, 1 = BT.709 primaries/transfer/matrix, 2 = BT.2020 + PQ, 3 = BT.709 with full-range ('420f') source frames
//   sw:      forbid the hardware encoder
#import "vtp.h"

static NSMutableArray<NSDictionary *> *gOut;
static CMFormatDescriptionRef gFmt;
static OSStatus gErr;

static void encoded(void *refcon, void *frameRefcon, OSStatus status, VTEncodeInfoFlags info, CMSampleBufferRef sb) {
    if (status) { gErr = status; return; }
    if (!sb) return;
    if (!gFmt) gFmt = CFRetain(CMSampleBufferGetFormatDescription(sb));
    CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sb);
    size_t len = CMBlockBufferGetDataLength(bb);
    NSMutableData *d = [NSMutableData dataWithLength:len];
    CMBlockBufferCopyDataBytes(bb, 0, len, d.mutableBytes);
    uint32_t flags = 1;
    CFArrayRef att = CMSampleBufferGetSampleAttachmentsArray(sb, false);
    if (att && CFArrayGetCount(att)) {
        CFDictionaryRef a = CFArrayGetValueAtIndex(att, 0);
        if (CFDictionaryGetValue(a, kCMSampleAttachmentKey_NotSync) == kCFBooleanTrue) flags = 0;
        if (CFDictionaryGetValue(a, kCMSampleAttachmentKey_IsDependedOnByOthers) == kCFBooleanFalse) flags |= 2;
    }
    CMTime pts = CMSampleBufferGetPresentationTimeStamp(sb), dts = CMSampleBufferGetDecodeTimeStamp(sb), dur = CMSampleBufferGetDuration(sb);
    if (!CMTIME_IS_VALID(dts)) dts = pts;
    @synchronized(gOut) {
        [gOut addObject:@{@"d": d, @"pts": @(pts.value), @"dts": @(dts.value), @"dur": @(dur.value), @"f": @(flags)}];
    }
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 12) { fprintf(stderr, "usage (see source)\n"); return 2; }
        uint32_t codec = vtp_fourcc(argv[1]);
        int w = atoi(argv[2]), h = atoi(argv[3]), fps = atoi(argv[4]), n = atoi(argv[5]), bfr = atoi(argv[6]), kbps = atoi(argv[7]);
        const char *profile = argv[8];
        int color = atoi(argv[9]), keyint = atoi(argv[10]);
        const char *out = argv[11];
        BOOL sw = argc > 12 && !strcmp(argv[12], "sw");
        BOOL ten = !strcmp(profile, "hevcmain10");
        gOut = [NSMutableArray array];

        NSDictionary *spec = sw ? @{(__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: @NO}
                                : @{(__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: @YES};
        VTCompressionSessionRef cs = NULL;
        OSStatus st = VTCompressionSessionCreate(NULL, w, h, codec, (__bridge CFDictionaryRef)spec, NULL, NULL, encoded, NULL, &cs);
        if (st) { printf("mkstream: VTCompressionSessionCreate %s %dx%d -> %d\n", argv[1], w, h, (int)st); return 1; }
        CFStringRef pl = kVTProfileLevel_H264_High_AutoLevel;
        if (!strcmp(profile, "main")) pl = kVTProfileLevel_H264_Main_AutoLevel;
        if (!strcmp(profile, "baseline")) pl = kVTProfileLevel_H264_Baseline_AutoLevel;
        if (!strcmp(profile, "hevcmain")) pl = kVTProfileLevel_HEVC_Main_AutoLevel;
        if (ten) pl = kVTProfileLevel_HEVC_Main10_AutoLevel;
#define SET(k, v) do { OSStatus e = VTSessionSetProperty(cs, k, v); if (e) printf("mkstream: set %s -> %d\n", #k, (int)e); } while (0)
        SET(kVTCompressionPropertyKey_ProfileLevel, pl);
        SET(kVTCompressionPropertyKey_RealTime, kCFBooleanFalse);
        SET(kVTCompressionPropertyKey_AllowFrameReordering, bfr ? kCFBooleanTrue : kCFBooleanFalse);
        SET(kVTCompressionPropertyKey_AverageBitRate, (__bridge CFNumberRef)@(kbps * 1000));
        SET(kVTCompressionPropertyKey_ExpectedFrameRate, (__bridge CFNumberRef)@(fps));
        SET(kVTCompressionPropertyKey_MaxKeyFrameInterval, (__bridge CFNumberRef)@(keyint));
        if (color == 1 || color == 3) {
            SET(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
            SET(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
            SET(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        } else if (color == 2) {
            SET(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_2020);
            SET(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ);
            SET(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_2020);
        }
        VTCompressionSessionPrepareToEncodeFrames(cs);
        CFTypeRef usingHW = NULL;
        VTSessionCopyProperty(cs, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, NULL, &usingHW);

        // Source frames: a 1024x1024 smooth noise texture that pans, plus fresh low-amplitude noise per frame.
        static uint8_t tex[1024][1024];
        uint32_t seed = 12345;
        for (int y = 0; y < 1024; y++) for (int x = 0; x < 1024; x++) { seed = seed * 1664525u + 1013904223u; tex[y][x] = seed >> 24; }
        for (int pass = 0; pass < 3; pass++)
            for (int y = 0; y < 1024; y++) for (int x = 0; x < 1024; x++)
                tex[y][x] = (tex[y][x] + tex[y][(x + 1) & 1023] + tex[(y + 1) & 1023][x] + tex[(y + 1) & 1023][(x + 1) & 1023]) >> 2;
        OSType pf = ten ? kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange : color == 3 ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
        NSDictionary *pba = @{(__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}};
        double t0 = vtp_now();
        for (int i = 0; i < n && !gErr; i++) {
            CVPixelBufferRef pb = NULL;
            CVReturn cr = CVPixelBufferCreate(NULL, w, h, pf, (__bridge CFDictionaryRef)pba, &pb);
            if (cr) { printf("mkstream: CVPixelBufferCreate %dx%d -> %d\n", w, h, cr); return 1; }
            CVPixelBufferLockBaseAddress(pb, 0);
            for (int plane = 0; plane < 2; plane++) {
                uint8_t *base = CVPixelBufferGetBaseAddressOfPlane(pb, plane);
                size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(pb, plane), ph = CVPixelBufferGetHeightOfPlane(pb, plane), pw = CVPixelBufferGetWidthOfPlane(pb, plane);
                size_t comps = plane ? pw * 2 : pw;
                for (size_t y = 0; y < ph; y++) {
                    uint8_t *row = base + y * bpr;
                    const uint8_t *trow = tex[(y * (plane ? 2 : 1) + i) & 1023];
                    if (ten) {
                        uint16_t *r16 = (uint16_t *)row;
                        for (size_t x = 0; x < comps; x++) { seed = seed * 1664525u + 1013904223u; int v = plane ? 128 + ((trow[(x + 2 * i) & 1023] - 128) >> 2) : 16 + ((trow[(x + 2 * i) & 1023] * 219) >> 8) + (int)((seed >> 29) & 3); r16[x] = (uint16_t)(v << 8); }
                    } else {
                        for (size_t x = 0; x < comps; x++) { seed = seed * 1664525u + 1013904223u; row[x] = plane ? (uint8_t)(128 + ((trow[(x + 2 * i) & 1023] - 128) >> 2)) : (uint8_t)(16 + ((trow[(x + 2 * i) & 1023] * 219) >> 8) + ((seed >> 29) & 3)); }
                    }
                }
            }
            CVPixelBufferUnlockBaseAddress(pb, 0);
            st = VTCompressionSessionEncodeFrame(cs, pb, CMTimeMake(i * 1000, fps * 1000), CMTimeMake(1000, fps * 1000), NULL, NULL, NULL);
            CVPixelBufferRelease(pb);
            if (st) { printf("mkstream: EncodeFrame %d -> %d\n", i, (int)st); break; }
        }
        OSStatus cst = VTCompressionSessionCompleteFrames(cs, kCMTimeInvalid);
        VTCompressionSessionInvalidate(cs);
        CFRelease(cs);
        if (st || cst || gErr || gOut.count == 0) { printf("mkstream: FAILED %s %dx%d encode=%d complete=%d callback=%d samples=%lu\n", argv[1], w, h, (int)st, (int)cst, (int)gErr, (unsigned long)gOut.count); return 1; }

        NSDictionary *atoms = (__bridge NSDictionary *)CMFormatDescriptionGetExtension(gFmt, kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms);
        VTPStream s = {0};
        s.codec = codec; s.width = w; s.height = h; s.timescale = fps * 1000; s.nsamples = (uint32_t)gOut.count;
        s.config = atoms[vtp_atom_name(codec)];
        s.samples = calloc(s.nsamples, sizeof(VTPSample));
        size_t total = 0;
        int reordered = 0, maxdelay = 0;
        for (uint32_t i = 0; i < s.nsamples; i++) {
            NSDictionary *o = gOut[i];
            NSData *d = o[@"d"];
            s.samples[i] = (VTPSample){[o[@"pts"] longLongValue], [o[@"dts"] longLongValue], [o[@"dur"] longLongValue], [o[@"f"] unsignedIntValue], (uint32_t)d.length, (uint8_t *)d.bytes};
            total += d.length;
            if (i && s.samples[i].pts < s.samples[i - 1].pts) reordered++;
        }
        // Reorder depth: for each sample, how many samples that come earlier in decode order have a later pts.
        for (uint32_t i = 0; i < s.nsamples; i++) { int c = 0; for (uint32_t j = 0; j < i; j++) if (s.samples[j].pts > s.samples[i].pts) c++; if (c > maxdelay) maxdelay = c; }
        vtp_save(out, &s);
        CMVideoDimensions dim = CMVideoFormatDescriptionGetDimensions(gFmt);
        printf("mkstream: %s %dx%d (fmt %dx%d) %d fps, %u samples, %zu bytes (%.0f kbps), config %s %lu bytes, hwEncoder=%s, pts-decreasing steps=%d, max frames held for reorder=%d, %.2fs -> %s\n",
               argv[1], w, h, dim.width, dim.height, fps, s.nsamples, total, total * 8.0 * fps / s.nsamples / 1000, vtp_atom_name(codec).UTF8String, (unsigned long)s.config.length,
               usingHW == kCFBooleanTrue ? "yes" : "no", reordered, maxdelay, vtp_now() - t0, out);
        printf("mkstream: first 12 samples in decode order (pts/1000 [K=sync, d=droppable]):");
        for (uint32_t i = 0; i < s.nsamples && i < 12; i++) printf(" %lld%s%s", s.samples[i].pts / 1000, s.samples[i].flags & 1 ? "K" : "", s.samples[i].flags & 2 ? "d" : "");
        printf("\n");
        printf("mkstream: format description extensions: %s\n", vtp_cfstr(CMFormatDescriptionGetExtensions(gFmt)));
    }
    return 0;
}
