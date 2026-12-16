// p03_pixbuf.m - what the output CVPixelBuffer looks like for each destinationImageBufferAttributes request,
// what the request costs, where the colour attachments come from, and how the output pool behaves.
// usage: p03_pixbuf attrs <stream.vts>      (one line + detail per attribute set)
//        p03_pixbuf color <vui709.vts> <novui.vts>
//        p03_pixbuf pool  <stream.vts>
#import "vtp.h"

static int gOK, gErr, gPrinted, gRetain;
static OSStatus gFirstErr;
static NSMutableSet *gSurfaces;
static NSMutableArray *gHeld;
static uint32_t gInfoOr;

static void describe(CVImageBufferRef img) {
    OSType pf = CVPixelBufferGetPixelFormatType(img);
    IOSurfaceRef surf = CVPixelBufferGetIOSurface(img);
    size_t w = CVPixelBufferGetWidth(img), h = CVPixelBufferGetHeight(img), np = CVPixelBufferGetPlaneCount(img);
    size_t el = 0, er = 0, et = 0, eb = 0;
    CVPixelBufferGetExtendedPixels(img, &el, &er, &et, &eb);
    CGRect clean = CVImageBufferGetCleanRect(img);
    CGSize disp = CVImageBufferGetDisplaySize(img), enc = CVImageBufferGetEncodedSize(img);
    printf("    pixel format '%s' %zux%zu, planes=%zu, IOSurface-backed=%s", vtp_4cc(pf), w, h, np, surf ? "yes" : "NO");
    if (surf) printf(" (surface %zux%zu, allocSize=%zu, id=%u)", IOSurfaceGetWidth(surf), IOSurfaceGetHeight(surf), IOSurfaceGetAllocSize(surf), IOSurfaceGetID(surf));
    printf("\n    cleanRect=(%.0f,%.0f %.0fx%.0f) displaySize=%.0fx%.0f encodedSize=%.0fx%.0f extendedPixels(l,r,t,b)=%zu,%zu,%zu,%zu dataSize=%zu\n",
           clean.origin.x, clean.origin.y, clean.size.width, clean.size.height, disp.width, disp.height, enc.width, enc.height, el, er, et, eb, CVPixelBufferGetDataSize(img));
    if (np == 0) printf("    plane -: %zux%zu bytesPerRow=%zu\n", w, h, CVPixelBufferGetBytesPerRow(img));
    for (size_t p = 0; p < np; p++) {
        printf("    plane %zu: %zux%zu bytesPerRow=%zu", p, CVPixelBufferGetWidthOfPlane(img, p), CVPixelBufferGetHeightOfPlane(img, p), CVPixelBufferGetBytesPerRowOfPlane(img, p));
        if (surf) printf(" (surface plane %zux%zu bpr=%zu bytesPerElement=%zu)", IOSurfaceGetWidthOfPlane(surf, p), IOSurfaceGetHeightOfPlane(surf, p), IOSurfaceGetBytesPerRowOfPlane(surf, p), IOSurfaceGetBytesPerElementOfPlane(surf, p));
        printf("\n");
    }
    CFDictionaryRef prop = CVBufferCopyAttachments(img, kCVAttachmentMode_ShouldPropagate);
    CFDictionaryRef nprop = CVBufferCopyAttachments(img, kCVAttachmentMode_ShouldNotPropagate);
    printf("    attachments (propagate): %s\n", vtp_cfstr(prop));
    printf("    attachments (do not propagate): %s\n", vtp_cfstr(nprop));
    if (prop) CFRelease(prop);
    if (nprop) CFRelease(nprop);
}

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    if (status || !img) { if (!gErr) gFirstErr = status; gErr++; return; }
    gOK++;
    gInfoOr |= info;
    IOSurfaceRef surf = CVPixelBufferGetIOSurface(img);
    @synchronized(gSurfaces) {
        if (surf) [gSurfaces addObject:@(IOSurfaceGetID(surf))];
        if (gRetain) [gHeld addObject:(__bridge id)img];
    }
    if (!gPrinted) { gPrinted = 1; if (ctx) describe(img); }
}

static VTDecompressionSessionRef make(CMVideoFormatDescriptionRef fmt, NSDictionary *attrs, int verbose, OSStatus *st) {
    VTDecompressionOutputCallbackRecord rec = {cb, verbose ? (void *)1 : NULL};
    VTDecompressionSessionRef ses = NULL;
    *st = VTDecompressionSessionCreate(NULL, fmt, NULL, (__bridge CFDictionaryRef)attrs, &rec, &ses);
    return ses;
}

static void reset(void) { gOK = gErr = gPrinted = 0; gFirstErr = 0; gInfoOr = 0; gSurfaces = [NSMutableSet set]; gHeld = [NSMutableArray array]; }

static void run_attrs(VTPStream *s, NSDictionary *attrs, const char *label) {
    CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
    OSStatus st;
    printf("\n  -- request: %s --\n", label);
    reset();
    VTDecompressionSessionRef ses = make(fmt, attrs, 1, &st);
    if (st) { printf("    VTDecompressionSessionCreate -> %d\n", (int)st); CFRelease(fmt); return; }
    // first frame: describe
    CMSampleBufferRef sb0 = vtp_sample(s, 0, fmt);
    VTDecompressionSessionDecodeFrame(ses, sb0, 0, NULL, NULL);
    CFRelease(sb0);
    CFTypeRef shared = NULL, hw = NULL, pool = NULL;
    VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_PixelBufferPoolIsShared, NULL, &shared);
    VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
    VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_PixelBufferPool, NULL, &pool);
    printf("    session: usingHW=%s PixelBufferPoolIsShared=%s; infoFlags of frame 0 = 0x%x%s\n", hw == kCFBooleanTrue ? "yes" : "no", shared == kCFBooleanTrue ? "true" : shared == kCFBooleanFalse ? "false" : "(n/a)", gInfoOr, gInfoOr & kVTDecodeInfo_ImageBufferModifiable ? " (ImageBufferModifiable)" : "");
    if (pool) { CFDictionaryRef pa = CVPixelBufferPoolGetPixelBufferAttributes((CVPixelBufferPoolRef)pool); printf("    session pool pixel buffer attributes: %s\n", vtp_cfstr(pa)); CFRelease(pool); }
    VTDecompressionSessionWaitForAsynchronousFrames(ses);
    // cost: 3 timed passes over the whole stream, async, frames released at once
    double best = 1e9, bestCpu = 0;
    for (int pass = 0; pass < 3; pass++) {
        double t0 = vtp_now(), c0 = vtp_cpu();
        for (uint32_t i = 0; i < s->nsamples; i++) {
            CMSampleBufferRef sb = vtp_sample(s, i, fmt);
            VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, (void *)(intptr_t)i, NULL);
            CFRelease(sb);
        }
        VTDecompressionSessionWaitForAsynchronousFrames(ses);
        double dt = vtp_now() - t0, dc = vtp_cpu() - c0;
        if (dt < best) { best = dt; bestCpu = dc; }
    }
    printf("    cost: best of 3 passes x %u frames (async, as fast as possible): %.3f ms/frame wall (%.0f fps), %.3f ms/frame CPU in this process; ok=%d err=%d (first %d); distinct IOSurfaces seen=%lu\n",
           s->nsamples, best * 1e3 / s->nsamples, s->nsamples / best, bestCpu * 1e3 / s->nsamples, gOK, gErr, (int)gFirstErr, (unsigned long)gSurfaces.count);
    VTDecompressionSessionInvalidate(ses);
    CFRelease(ses);
    CFRelease(fmt);
}

static void color_case(VTPStream *s, NSDictionary *ext, int paramsets, const char *label) {
    OSStatus st;
    CMVideoFormatDescriptionRef fmt = paramsets ? vtp_fmt_paramsets(s, &st, NULL) : vtp_fmt_atoms(s, ext);
    reset();
    VTDecompressionSessionRef ses = make(fmt, nil, 0, &st);
    if (st) { printf("  %s: create -> %d\n", label, (int)st); return; }
    gRetain = 1;
    CMSampleBufferRef sb = vtp_sample(s, 0, fmt);
    VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL);
    CFRelease(sb);
    gRetain = 0;
    printf("  %s\n", label);
    if (gHeld.count) {
        CVImageBufferRef img = (__bridge CVImageBufferRef)gHeld[0];
        CFDictionaryRef prop = CVBufferCopyAttachments(img, kCVAttachmentMode_ShouldPropagate);
        NSDictionary *d = (__bridge NSDictionary *)prop;
        printf("      -> primaries=%s transfer=%s matrix=%s pixfmt='%s' chromaLoc=%s ColorInfoGuessedBy=%s\n",
               [[d[(__bridge NSString *)kCVImageBufferColorPrimariesKey] description] UTF8String] ?: "(absent)",
               [[d[(__bridge NSString *)kCVImageBufferTransferFunctionKey] description] UTF8String] ?: "(absent)",
               [[d[(__bridge NSString *)kCVImageBufferYCbCrMatrixKey] description] UTF8String] ?: "(absent)",
               vtp_4cc(CVPixelBufferGetPixelFormatType(img)),
               [[d[(__bridge NSString *)kCVImageBufferChromaLocationTopFieldKey] description] UTF8String] ?: "(absent)",
               [[d[@"ColorInfoGuessedBy"] description] UTF8String] ?: "(absent)");
        if (prop) CFRelease(prop);
    } else printf("      -> no frame (err %d)\n", (int)gFirstErr);
    VTDecompressionSessionInvalidate(ses);
    CFRelease(ses);
    CFRelease(fmt);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 3) return 2;
        VTPStream *s = vtp_load(argv[2]);
        NSString *PF = (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey, *IOS = (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey, *MTL = (__bridge NSString *)kCVPixelBufferMetalCompatibilityKey;
        if (!strcmp(argv[1], "attrs")) {
            printf("== %s: %s %dx%d ==\n", strrchr(argv[2], '/') + 1, vtp_4cc(s->codec), s->width, s->height);
            run_attrs(s, nil, "NULL (no destination attributes)");
            run_attrs(s, @{IOS: @{}}, "IOSurfaceProperties = {} only");
            run_attrs(s, @{MTL: @YES}, "MetalCompatibility = true only");
            run_attrs(s, @{PF: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)}, "PixelFormatType = '420v'");
            run_attrs(s, @{PF: @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)}, "PixelFormatType = '420f'");
            run_attrs(s, @{PF: @[@(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)], IOS: @{}}, "PixelFormatType = ['420v','420f'] + IOSurfaceProperties (what native-media.rs asks for)");
            run_attrs(s, @{PF: @(kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange)}, "PixelFormatType = 'x420'");
            run_attrs(s, @{PF: @(kCVPixelFormatType_32BGRA)}, "PixelFormatType = 'BGRA'");
            run_attrs(s, @{PF: @(kCVPixelFormatType_32BGRA), IOS: @{}, MTL: @YES}, "PixelFormatType = 'BGRA' + IOSurfaceProperties + MetalCompatibility");
            run_attrs(s, @{PF: @(kCVPixelFormatType_420YpCbCr8Planar)}, "PixelFormatType = 'y420' (planar I420)");
            // supported pixel formats reported by a live session
            CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
            OSStatus st;
            reset();
            VTDecompressionSessionRef ses = make(fmt, nil, 0, &st);
            CFTypeRef q = NULL, p = NULL;
            OSStatus s1 = VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_SupportedPixelFormatsOrderedByQuality, NULL, &q);
            OSStatus s2 = VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_SupportedPixelFormatsOrderedByPerformance, NULL, &p);
            printf("\n  SupportedPixelFormatsOrderedByQuality (%d):", (int)s1);
            for (NSNumber *n in (__bridge NSArray *)q) printf(" '%s'", vtp_4cc(n.unsignedIntValue));
            printf("\n  SupportedPixelFormatsOrderedByPerformance (%d):", (int)s2);
            for (NSNumber *n in (__bridge NSArray *)p) printf(" '%s'", vtp_4cc(n.unsignedIntValue));
            printf("\n");
            VTDecompressionSessionInvalidate(ses);
        } else if (!strcmp(argv[1], "color")) {
            VTPStream *nv = vtp_load(argv[3]);
            NSDictionary *bt2020 = @{(__bridge NSString *)kCMFormatDescriptionExtension_ColorPrimaries: (__bridge NSString *)kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                                     (__bridge NSString *)kCMFormatDescriptionExtension_TransferFunction: (__bridge NSString *)kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
                                     (__bridge NSString *)kCMFormatDescriptionExtension_YCbCrMatrix: (__bridge NSString *)kCMFormatDescriptionYCbCrMatrix_ITU_R_2020};
            NSDictionary *bt601 = @{(__bridge NSString *)kCMFormatDescriptionExtension_ColorPrimaries: (__bridge NSString *)kCMFormatDescriptionColorPrimaries_SMPTE_C,
                                    (__bridge NSString *)kCMFormatDescriptionExtension_TransferFunction: (__bridge NSString *)kCMFormatDescriptionTransferFunction_ITU_R_709_2,
                                    (__bridge NSString *)kCMFormatDescriptionExtension_YCbCrMatrix: (__bridge NSString *)kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4};
            NSDictionary *full = @{(__bridge NSString *)kCMFormatDescriptionExtension_FullRangeVideo: @YES};
            printf("== colour attachment provenance: %s ==\n", strrchr(argv[2], '/') + 1);
            color_case(s, nil, 0, "atoms only, no colour extensions");
            color_case(s, nil, 1, "format description from parameter sets");
            color_case(s, bt2020, 0, "atoms + extensions claiming BT.2020 / PQ");
            color_case(s, full, 0, "atoms + FullRangeVideo = true extension");
            printf("== colour attachment provenance: %s ==\n", strrchr(argv[3], '/') + 1);
            color_case(nv, nil, 0, "atoms only, no colour extensions");
            color_case(nv, nil, 1, "format description from parameter sets");
            color_case(nv, bt601, 0, "atoms + extensions claiming SMPTE-C / BT.601");
            color_case(nv, bt2020, 0, "atoms + extensions claiming BT.2020 / PQ");
            color_case(nv, full, 0, "atoms + FullRangeVideo = true extension");
        } else if (!strcmp(argv[1], "pool")) {
            CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
            OSStatus st;
            for (int retain = 0; retain <= 1; retain++) {
                reset();
                gRetain = retain;
                VTDecompressionSessionRef ses = make(fmt, nil, 0, &st);
                OSStatus firstCall = 0;
                double t0 = vtp_now();
                for (int loop = 0; loop < 2; loop++)
                    for (uint32_t i = 0; i < s->nsamples; i++) {
                        CMSampleBufferRef sb = vtp_sample(s, i, fmt);
                        OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL);
                        if (ds && !firstCall) firstCall = ds;
                        CFRelease(sb);
                    }
                VTDecompressionSessionWaitForAsynchronousFrames(ses);
                printf("  pool (%s, %dx%d): %s every output: %d frames ok, %d errors (first %d, first call error %d), distinct IOSurface ids = %lu, %.0f ms\n", vtp_4cc(s->codec), s->width, s->height,
                       retain ? "RETAIN" : "release", gOK, gErr, (int)gFirstErr, (int)firstCall, (unsigned long)gSurfaces.count, (vtp_now() - t0) * 1e3);
                gRetain = 0;
                [gHeld removeAllObjects];
                VTDecompressionSessionInvalidate(ses);
                CFRelease(ses);
            }
        }
    }
    return 0;
}
