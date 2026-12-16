// Probe 4: encoder input. Which pixel formats are native, what the session's pixel buffer pool is,
// what BGRA / P010 / non-IOSurface input costs.
// Usage: p4_input attrs | cost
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
static NSString *fmt_list(id v) {
    if (!v) return @"-";
    NSArray *a = [v isKindOfClass:[NSArray class]] ? v : @[v];
    NSMutableArray *o = [NSMutableArray array];
    for (NSNumber *n in a) [o addObject:[NSString stringWithUTF8String:fcc(n.unsignedIntValue)]];
    return [o componentsJoinedByString:@" "];
}
static NSString *oneline(id v) {
    NSString *s = [[[v description] componentsSeparatedByCharactersInSet:[NSCharacterSet newlineCharacterSet]] componentsJoinedByString:@" "];
    while ([s containsString:@"  "]) s = [s stringByReplacingOccurrencesOfString:@"  " withString:@" "];
    return s;
}

static void t_attrs(void) {
    printf("### encoder-native pixel buffer attributes and the session pool (1920x1080)\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        OSStatus st; VTCompressionSessionRef s = open_session(1920, 1080, ENCS[k].codec, spec_for(ENCS[k]), nil, @[], NULL, &st, NULL, false);
        if (!s) continue;
        NSDictionary *a = copy_prop(s, kVTCompressionPropertyKey_VideoEncoderPixelBufferAttributes, &st);
        printf("attrs %-8s VideoEncoderPixelBufferAttributes(%s): formats=[%s]\n", ENCS[k].name, vt_err_name(st), [fmt_list(a[(id)kCVPixelBufferPixelFormatTypeKey]) UTF8String]);
        NSMutableDictionary *rest = [[a mutableCopy] autorelease]; [rest removeObjectForKey:(id)kCVPixelBufferPixelFormatTypeKey];
        printf("      other keys: %s\n", [oneline(rest) UTF8String]);
        CVPixelBufferPoolRef pool = VTCompressionSessionGetPixelBufferPool(s);
        printf("      GetPixelBufferPool with NULL sourceImageBufferAttributes -> %s ; PixelBufferPoolIsShared=%s", pool ? "non-NULL" : "NULL", prop_str(s, kVTCompressionPropertyKey_PixelBufferPoolIsShared));
        if (pool) { CVPixelBufferRef pb = NULL; CVReturn r = CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &pb);
            if (r == kCVReturnSuccess) { printf(" ; a buffer from it: %s %zux%zu iosurface=%s", fcc(CVPixelBufferGetPixelFormatType(pb)), CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), CVPixelBufferGetIOSurface(pb) ? "YES" : "no"); CVPixelBufferRelease(pb); }
            else printf(" ; CreatePixelBuffer -> %d", r); }
        printf("\n");
        close_session(s);
    }
    printf("### session pool when the client states its source format in sourceImageBufferAttributes\n");
    OSType fmts[] = { kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, kCVPixelFormatType_420YpCbCr8Planar };
    for (int k = 0; k < NENC; k++) for (size_t f = 0; f < sizeof fmts / sizeof fmts[0]; f++) @autoreleasepool {
        NSDictionary *src = @{ (id)kCVPixelBufferPixelFormatTypeKey: @(fmts[f]), (id)kCVPixelBufferWidthKey: @1920, (id)kCVPixelBufferHeightKey: @1080 };
        OSStatus st; VTCompressionSessionRef s = open_session(1920, 1080, ENCS[k].codec, spec_for(ENCS[k]), src, @[], NULL, &st, NULL, false);
        if (!s) continue;
        VTCompressionSessionPrepareToEncodeFrames(s);
        CVPixelBufferPoolRef pool = VTCompressionSessionGetPixelBufferPool(s);
        printf("pool %-8s source=%s shared=%s pool=%s", ENCS[k].name, fcc(fmts[f]), prop_str(s, kVTCompressionPropertyKey_PixelBufferPoolIsShared), pool ? "yes" : "NULL");
        if (pool) {
            NSDictionary *pa = (NSDictionary *)CVPixelBufferPoolGetPixelBufferAttributes(pool);
            CVPixelBufferRef pb = NULL; CVReturn r = CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &pb);
            printf(" poolFormats=[%s] hasIOSurfaceKey=%d", [fmt_list(pa[(id)kCVPixelBufferPixelFormatTypeKey]) UTF8String], pa[(id)kCVPixelBufferIOSurfacePropertiesKey] != nil);
            if (r == kCVReturnSuccess) {
                IOSurfaceRef io = CVPixelBufferGetIOSurface(pb);
                printf(" buffer: %s %zux%zu iosurface=%s planes=%zu bytesPerRow0=%zu", fcc(CVPixelBufferGetPixelFormatType(pb)), CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), io ? "YES" : "no", CVPixelBufferGetPlaneCount(pb), CVPixelBufferIsPlanar(pb) ? CVPixelBufferGetBytesPerRowOfPlane(pb, 0) : CVPixelBufferGetBytesPerRow(pb));
                NSDictionary *att = [(id)CVBufferCopyAttachments(pb, kCVAttachmentMode_ShouldPropagate) autorelease];
                printf(" attachments=%s", [oneline(att) UTF8String]);
                CVPixelBufferRelease(pb);
            } else printf(" CreatePixelBuffer -> %d", r);
        }
        printf("\n");
        close_session(s);
    }
}

typedef struct { int out, err; double wall, self_cpu, xpc_cpu; size_t bytes; OSStatus firstErr; } Perf;
static Perf encode_n(Enc e, int w, int h, FrameRing *ring, int n, NSArray *props) {
    Perf p; memset(&p, 0, sizeof p);
    Collector c; collector_init(&c, false);
    OSStatus st; int nf;
    VTCompressionSessionRef s = open_session(w, h, e.codec, spec_for(e), nil, props, &c, &st, &nf, false);
    if (!s) { p.firstErr = st; return p; }
    VTCompressionSessionPrepareToEncodeFrames(s);
    // warm-up: 5 frames, not measured
    for (int i = 0; i < 5; i++) encode_idx(s, ring_at(ring, i), i, 30, nil, NULL);
    VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    int base = collector_count(&c);
    int nx; XpcSnap x0 = xpc_snapshot(); double c0 = self_cpu_s(), t0 = now_s();
    for (int i = 5; i < 5 + n; i++) { OSStatus r = encode_idx(s, ring_at(ring, i), i, 30, nil, NULL); if (r != noErr && p.firstErr == noErr) p.firstErr = r; }
    VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    p.wall = now_s() - t0; p.self_cpu = self_cpu_s() - c0; p.xpc_cpu = xpc_delta(&x0, &nx);
    for (int i = base; i < c.count; i++) { if (c.recs[i].status != noErr) { p.err++; if (p.firstErr == noErr) p.firstErr = c.recs[i].status; } else if (c.recs[i].bytes) { p.out++; p.bytes += c.recs[i].bytes; } }
    close_session(s); collector_free(&c);
    return p;
}

// A CVPixelBuffer over plain malloc memory (no IOSurface): CVPixelBufferCreate without the IOSurface key.
static void t_cost(int first, int last) {
    const int W = 1920, H = 1080, N = 120;
    printf("### input cost, %dx%d, %d frames unpaced after 5 warm-up frames, RealTime=true, no reordering, 6 Mbps\n", W, H, N);
    printf("    cpu columns are CPU-milliseconds per frame: self = this process (user+system), xpc = the VTEncoderXPCService instance(s) serving this process\n");
    struct { const char *name; OSType fmt; bool iosurf; } inputs[] = {
        {"420v IOSurface", kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true},
        {"420v malloc", kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, false},
        {"420f IOSurface", kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, true},
        {"BGRA IOSurface", kCVPixelFormatType_32BGRA, true},
        {"BGRA malloc", kCVPixelFormatType_32BGRA, false},
        {"x420 IOSurface (P010)", kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, true},
        {"y420 malloc (I420)", kCVPixelFormatType_420YpCbCr8Planar, false},
    };
    for (size_t f = 0; f < sizeof inputs / sizeof inputs[0]; f++) {
        if ((int)f < first || (int)f > last) continue;
        FrameRing ring = ring_make(W, H, inputs[f].fmt, inputs[f].iosurf, 12);
        printf("input %-22s backing=%s\n", inputs[f].name, CVPixelBufferGetIOSurface(ring.bufs[0]) ? "IOSurface" : "malloc");
        for (int k = 0; k < NENC; k++) @autoreleasepool {
            bool hevc = ENCS[k].codec != 'avc1';
            NSMutableArray *props = [NSMutableArray arrayWithArray:@[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO],
                @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_AverageBitRate, @6000000], @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600] ]];
            if (hevc && inputs[f].fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange) [props addObject:@[(id)kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_HEVC_Main10_AutoLevel]];
            Perf p = encode_n(ENCS[k], W, H, &ring, N, props);
            fflush(stdout);
            printf("   %-8s out=%3d err=%d firstErr=%s  %.1f fps  wall/frame=%.2f ms  cpu/frame self=%.2f ms xpc=%.2f ms  %.0f kbps\n", ENCS[k].name, p.out, p.err, vt_err_name(p.firstErr),
                   p.wall > 0 ? p.out / p.wall : 0, p.out ? p.wall * 1000 / p.out : 0, p.out ? p.self_cpu * 1000 / p.out : 0, p.out ? p.xpc_cpu * 1000 / p.out : 0, p.bytes * 8.0 / (N / 30.0) / 1000);
        }
        ring_free(&ring); fflush(stdout);
    }
    if (last < 6) return;
    printf("### 10-bit input into an 8-bit profile / H.264: what comes out (bit depth in the format description)\n");
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, true, 4);
    for (int k = 0; k < 4; k++) @autoreleasepool {
        Collector c; collector_init(&c, true); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ], &c, &st, &nf, false);
        for (int i = 0; i < 4; i++) encode_idx(s, ring_at(&ring, i), i, 30, nil, NULL);
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        printf("p010-default %-8s ProfileLevel after encode=%s", ENCS[k].name, prop_str(s, kVTCompressionPropertyKey_ProfileLevel));
        for (int i = 0; i < c.count; i++) if (c.recs[i].sbuf) { NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(CMSampleBufferGetFormatDescription(c.recs[i].sbuf)); printf(" BitsPerComponent=%s Depth=%s status=%s", [[ext[(id)kCMFormatDescriptionExtension_BitsPerComponent] description] UTF8String], [[ext[(id)kCMFormatDescriptionExtension_Depth] description] UTF8String], vt_err_name(c.recs[i].status)); break; }
        else { printf(" first output status=%s", vt_err_name(c.recs[i].status)); break; }
        printf("\n");
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

int main(int argc, char **argv) {
    if (argc < 2 || strcmp(argv[1], "attrs") == 0) t_attrs();
    // cost [first last]: indexes into the input list (0..6), so that one run stays under two minutes
    if (argc < 2 || strcmp(argv[1], "cost") == 0) t_cost(argc > 2 ? atoi(argv[2]) : 0, argc > 3 ? atoi(argv[3]) : 6);
    return 0;
}
