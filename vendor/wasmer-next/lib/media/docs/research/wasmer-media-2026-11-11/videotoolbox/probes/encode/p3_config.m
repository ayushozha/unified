// Probe 3: every WebCodecs VideoEncoderConfig field against six encoder selections:
//   h264-hw, h264-sw, hevc-hw, hevc-sw, h264-ll (low-latency spec), hevc-ll (low-latency spec)
// Usage: p3_config [test-name ...]   (no args = all tests)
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

static int g_ring_n = 12; // distinct source frames; rate tests set this to the frame count so that no picture repeats
typedef NSDictionary * (^FrameProps)(int i);
typedef void (^Hook)(VTCompressionSessionRef s, int i, CVPixelBufferRef *override);

typedef struct {
    bool ok; OSStatus create; int nfail;
    int nout, ndropped, nerr; size_t total_bytes;
    double kbps;
    char pattern[512];   // one char per output in output order
    int key_src[64]; int nkeys;
    Collector c;
} Res;

static bool is_key(OutRec *r) { return r->sbuf && r->not_sync != 1; }

// pattern chars: K key; P inter & referenced/unknown; p inter & IsDependedOnByOthers=false; for HEVC digits show temporal id of the slice NAL.
static void analyse(Res *res, bool hevc, int fps, int nframes) {
    Collector *c = &res->c;
    res->nout = 0; res->ndropped = 0; res->nerr = 0; res->total_bytes = 0; res->nkeys = 0;
    int pi = 0;
    for (int i = 0; i < c->count; i++) {
        OutRec *r = &c->recs[i];
        if (r->status != noErr) { res->nerr++; if (pi < 510) res->pattern[pi++] = 'E'; continue; }
        if (r->flags & kVTEncodeInfo_FrameDropped || !r->sbuf) { res->ndropped++; if (pi < 510) res->pattern[pi++] = 'x'; continue; }
        res->nout++; res->total_bytes += r->bytes;
        char ch = is_key(r) ? 'K' : (r->depended_on == 0 ? 'p' : 'P');
        if (is_key(r) && res->nkeys < 64) res->key_src[res->nkeys++] = r->src_index;
        if (pi < 510) res->pattern[pi++] = ch;
    }
    res->pattern[pi] = 0;
    res->kbps = res->total_bytes * 8.0 / ((double)nframes / fps) / 1000.0;
}

static Res run_case(Enc e, int w, int h, int n, int fps, NSArray *props, OSType fmt, FrameProps fp, Hook hook, bool quiet) {
    Res res; memset(&res, 0, sizeof res);
    collector_init(&res.c, true);
    VTCompressionSessionRef s = open_session(w, h, e.codec, spec_for(e), nil, props, &res.c, &res.create, &res.nfail, quiet);
    if (!s) return res;
    static FrameRing ring; static int rw, rh, rn = -1, rsz; static OSType rf;
    if (rw != w || rh != h || rf != fmt || rn != g_temporal_noise || rsz != g_ring_n) { if (ring.bufs) ring_free(&ring); ring = ring_make(w, h, fmt, true, g_ring_n); rw = w; rh = h; rf = fmt; rn = g_temporal_noise; rsz = g_ring_n; }
    for (int i = 0; i < n; i++) {
        CVPixelBufferRef pb = ring_at(&ring, i);
        if (hook) hook(s, i, &pb);
        OSStatus r = encode_idx(s, pb, i, fps, fp ? fp(i) : nil, NULL);
        if (r != noErr && !quiet) printf("  [%s] EncodeFrame(%d) -> %s\n", e.name, i, vt_err_name(r));
    }
    OSStatus cs = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    if (cs != noErr && !quiet) printf("  [%s] CompleteFrames -> %s\n", e.name, vt_err_name(cs));
    close_session(s);
    analyse(&res, e.codec != 'avc1', fps, n);
    res.ok = true;
    return res;
}
static void res_free(Res *r) { collector_free(&r->c); }
static NSString *keys_str(Res *r) { NSMutableString *s = [NSMutableString string]; for (int i = 0; i < r->nkeys; i++) [s appendFormat:@"%s%d", i ? "," : "", r->key_src[i]]; return s; }
static NSArray *base_props(int bitrate) {
    return @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, @600],
              @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_AverageBitRate, @(bitrate)] ];
}
static NSArray *with(NSArray *a, NSArray *b) { return [a arrayByAddingObjectsFromArray:b]; }
static OSStatus try_set(Enc e, CFStringRef key, id value, int w, int h) {
    OSStatus st; VTCompressionSessionRef s = open_session(w, h, e.codec, spec_for(e), nil, @[], NULL, &st, NULL, true);
    if (!s) return st;
    OSStatus r = VTSessionSetProperty(s, key, (CFTypeRef)value);
    close_session(s); return r;
}
static void frame_size_stats(Res *r, double *mean, double *sd, size_t *mn, size_t *mx) {
    double sum = 0, sq = 0; int n = 0; *mn = SIZE_MAX; *mx = 0;
    for (int i = 0; i < r->c.count; i++) { OutRec *o = &r->c.recs[i]; if (!o->sbuf || is_key(o)) continue; sum += o->bytes; sq += (double)o->bytes * o->bytes; n++; if (o->bytes < *mn) *mn = o->bytes; if (o->bytes > *mx) *mx = o->bytes; }
    *mean = n ? sum / n : 0; *sd = n ? sqrt(fmax(0, sq / n - (*mean) * (*mean))) : 0;
}
static int count_nal_type(Res *r, bool hevc, int type, int *layer1) {
    int cnt = 0; if (layer1) *layer1 = 0;
    for (int i = 0; i < r->c.count; i++) {
        OutRec *o = &r->c.recs[i]; if (!o->sbuf) continue;
        NSData *d = sample_bytes(o->sbuf); const uint8_t *p = d.bytes; size_t off = 0;
        while (off + 4 <= d.length) {
            uint32_t len = (p[off] << 24) | (p[off + 1] << 16) | (p[off + 2] << 8) | p[off + 3]; off += 4;
            if (off + len > d.length || len < 2) break;
            int t = hevc ? (p[off] >> 1) & 0x3f : p[off] & 0x1f;
            if (t == type) cnt++;
            if (hevc && layer1 && ((((p[off] & 1) << 5) | (p[off + 1] >> 3)) != 0)) (*layer1)++;
            off += len;
        }
    }
    return cnt;
}
// per-output layer string: H.264 -> nal_ref_idc of first VCL NAL; HEVC -> temporal id of first VCL NAL
static NSString *layer_str(Res *r, bool hevc) {
    NSMutableString *s = [NSMutableString string];
    for (int i = 0; i < r->c.count; i++) {
        OutRec *o = &r->c.recs[i]; if (!o->sbuf) { [s appendString:@"x"]; continue; }
        NSData *d = sample_bytes(o->sbuf); const uint8_t *p = d.bytes; size_t off = 0; int v = -1;
        while (off + 4 <= d.length) {
            uint32_t len = (p[off] << 24) | (p[off + 1] << 16) | (p[off + 2] << 8) | p[off + 3]; off += 4;
            if (off + len > d.length || len < 2) break;
            int t = hevc ? (p[off] >> 1) & 0x3f : p[off] & 0x1f;
            bool vcl = hevc ? t < 32 : (t >= 1 && t <= 5);
            if (vcl) { v = hevc ? (p[off + 1] & 7) - 1 : (p[off] >> 5) & 3; break; }
            off += len;
        }
        [s appendFormat:@"%d", v];
    }
    return s;
}

#define W 1280
#define H 720
#define NV12 kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange

// ---------------- tests ----------------
static void t_bitrate(void) {
    g_temporal_noise = 10; g_ring_n = 120;
    printf("\n### bitrate: AverageBitRate 1 Mbps vs 4 Mbps, 90 frames 1280x720@30, content with +-10 per-frame luma noise\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        Res a = run_case(ENCS[k], W, H, 90, 30, base_props(1000000), NV12, nil, nil, false);
        Res b = run_case(ENCS[k], W, H, 90, 30, base_props(4000000), NV12, nil, nil, false);
        printf("bitrate %-8s create=%s target1000k->%.0f kbps (out=%d)  target4000k->%.0f kbps (out=%d)\n", ENCS[k].name, vt_err_name(a.create), a.kbps, a.nout, b.kbps, b.nout);
        res_free(&a); res_free(&b);
    }
    g_temporal_noise = 0; g_ring_n = 12;
}
static void t_cbr(void) {
    g_temporal_noise = 10; g_ring_n = 120;
    printf("\n### bitrateMode constant: ConstantBitRate=2 Mbps (no AverageBitRate), 90 frames\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_ConstantBitRate, @2000000] ];
        OSStatus st = try_set(ENCS[k], kVTCompressionPropertyKey_ConstantBitRate, @2000000, W, H);
        Res a = run_case(ENCS[k], W, H, 90, 30, p, NV12, nil, nil, true);
        double mean, sd; size_t mn, mx; frame_size_stats(&a, &mean, &sd, &mn, &mx);
        bool hevc = ENCS[k].codec != 'avc1';
        int filler = count_nal_type(&a, hevc, hevc ? 38 : 12, NULL);
        printf("cbr %-8s set=%s out=%d err=%d -> %.0f kbps; inter-frame bytes mean=%.0f sd=%.0f min=%zu max=%zu; filler NALs=%d\n", ENCS[k].name, vt_err_name(st), a.nout, a.nerr, a.kbps, mean, sd, mn, mx, filler);
        res_free(&a);
        // for comparison: ABR at the same target
        Res b = run_case(ENCS[k], W, H, 90, 30, base_props(2000000), NV12, nil, nil, true);
        frame_size_stats(&b, &mean, &sd, &mn, &mx);
        printf("    (AverageBitRate 2000k for comparison: %.0f kbps; inter-frame bytes mean=%.0f sd=%.0f min=%zu max=%zu)\n", b.kbps, mean, sd, mn, mx);
        res_free(&b);
    }
    printf("### CBR padding check: 90 identical frames (nothing to encode after the key frame), 2 Mbps\n");
    g_temporal_noise = 0; g_ring_n = 1;
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        if (try_set(ENCS[k], kVTCompressionPropertyKey_ConstantBitRate, @2000000, W, H) != noErr) continue;
        bool hevc = ENCS[k].codec != 'avc1';
        NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_ConstantBitRate, @2000000] ];
        Res a = run_case(ENCS[k], W, H, 90, 30, p, NV12, nil, nil, true);
        Res b = run_case(ENCS[k], W, H, 90, 30, base_props(2000000), NV12, nil, nil, true);
        double mean, sd; size_t mn, mx; frame_size_stats(&a, &mean, &sd, &mn, &mx);
        printf("cbr-static %-8s ConstantBitRate 2000k -> %.0f kbps (inter-frame bytes mean=%.0f min=%zu max=%zu, filler NALs=%d) ; AverageBitRate 2000k -> %.0f kbps\n", ENCS[k].name, a.kbps, mean, mn, mx, count_nal_type(&a, hevc, hevc ? 38 : 12, NULL), b.kbps);
        res_free(&a); res_free(&b);
    }
    g_temporal_noise = 10; g_ring_n = 120;
    printf("### DataRateLimits (hard cap 125000 bytes / 1 s = 1 Mbps) with AverageBitRate 4 Mbps\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        OSStatus st = try_set(ENCS[k], kVTCompressionPropertyKey_DataRateLimits, @[@125000, @1.0], W, H);
        Res a = run_case(ENCS[k], W, H, 90, 30, with(base_props(4000000), @[ @[(id)kVTCompressionPropertyKey_DataRateLimits, @[@125000, @1.0]] ]), NV12, nil, nil, true);
        printf("datarate %-8s set=%s -> %.0f kbps (out=%d dropped=%d)\n", ENCS[k].name, vt_err_name(st), a.kbps, a.nout, a.ndropped);
        res_free(&a);
    }
    g_temporal_noise = 0; g_ring_n = 12;
}
static void t_vbr(void) {
    g_temporal_noise = 10; g_ring_n = 120;
    printf("\n### bitrateMode variable (macOS 26 keys): VariableBitRate=2 Mbps + VBVMaxBitRate=4 Mbps\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        OSStatus s1 = try_set(ENCS[k], kVTCompressionPropertyKey_VariableBitRate, @2000000, W, H);
        OSStatus s2 = try_set(ENCS[k], kVTCompressionPropertyKey_VBVMaxBitRate, @4000000, W, H);
        NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30],
                        @[(id)kVTCompressionPropertyKey_VariableBitRate, @2000000], @[(id)kVTCompressionPropertyKey_VBVMaxBitRate, @4000000] ];
        Res a = run_case(ENCS[k], W, H, 90, 30, p, NV12, nil, nil, true);
        printf("vbr %-8s set VariableBitRate=%s VBVMaxBitRate=%s -> %.0f kbps (out=%d err=%d)\n", ENCS[k].name, vt_err_name(s1), vt_err_name(s2), a.kbps, a.nout, a.nerr);
        res_free(&a);
    }
    g_temporal_noise = 0; g_ring_n = 12;
}
static void t_quantizer(void) {
    printf("\n### bitrateMode quantizer\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        OSStatus st; VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, @[], NULL, &st, NULL, true);
        OSStatus qs; id v = copy_prop(s, kVTCompressionPropertyKey_SupportsBaseFrameQP, &qs);
        close_session(s);
        printf("quantizer %-8s SupportsBaseFrameQP: copy=%s value=%s\n", ENCS[k].name, vt_err_name(qs), v ? [[v description] UTF8String] : "NULL");
        // per-frame BaseFrameQP regardless of what the property said
        for (int qp = 20; qp <= 40; qp += 20) {
            NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30] ];
            Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, ^NSDictionary *(int i) { return @{(id)kVTEncodeFrameOptionKey_BaseFrameQP: @(qp)}; }, nil, true);
            printf("   BaseFrameQP=%d per frame, no bitrate: out=%d err=%d dropped=%d -> %.0f kbps\n", qp, a.nout, a.nerr, a.ndropped, a.kbps);
            res_free(&a);
        }
        // session-level alternatives
        for (int q = 0; q < 2; q++) {
            double quality = q ? 0.8 : 0.3;
            OSStatus qst = try_set(ENCS[k], kVTCompressionPropertyKey_Quality, @(quality), W, H);
            NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_Quality, @(quality)] ];
            Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, nil, nil, true);
            printf("   Quality=%.1f: set=%s out=%d -> %.0f kbps\n", quality, vt_err_name(qst), a.nout, a.kbps);
            res_free(&a);
        }
        for (int q = 0; q < 2; q++) {
            double cq = q ? 0.8 : 0.3;
            OSStatus qst = try_set(ENCS[k], kVTCompressionPropertyKey_ConstantQualityFactor, @(cq), W, H);
            NSArray *p = @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_ConstantQualityFactor, @(cq)] ];
            Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, nil, nil, true);
            printf("   ConstantQualityFactor=%.1f: set=%s out=%d -> %.0f kbps\n", cq, vt_err_name(qst), a.nout, a.kbps);
            res_free(&a);
        }
        for (int q = 0; q < 2; q++) {
            int qp = q ? 40 : 20;
            OSStatus s1 = try_set(ENCS[k], kVTCompressionPropertyKey_MaxAllowedFrameQP, @(qp), W, H);
            OSStatus s2 = try_set(ENCS[k], kVTCompressionPropertyKey_MinAllowedFrameQP, @(qp), W, H);
            NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_MinAllowedFrameQP, @(qp)], @[(id)kVTCompressionPropertyKey_MaxAllowedFrameQP, @(qp)] ]);
            Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, nil, nil, true);
            printf("   Min=Max AllowedFrameQP=%d (+AverageBitRate 2000k): setMax=%s setMin=%s out=%d dropped=%d -> %.0f kbps\n", qp, vt_err_name(s1), vt_err_name(s2), a.nout, a.ndropped, a.kbps);
            res_free(&a);
        }
    }
}
static void t_realtime(void) {
    printf("\n### latencyMode realtime: property acceptance\n");
    struct { CFStringRef key; id value; const char *name; } sets[] = {
        {kVTCompressionPropertyKey_RealTime, @YES, "RealTime=true"},
        {kVTCompressionPropertyKey_AllowFrameReordering, @NO, "AllowFrameReordering=false"},
        {kVTCompressionPropertyKey_AllowFrameReordering, @YES, "AllowFrameReordering=true"},
        {kVTCompressionPropertyKey_MaxFrameDelayCount, @0, "MaxFrameDelayCount=0"},
        {kVTCompressionPropertyKey_MaxFrameDelayCount, @1, "MaxFrameDelayCount=1"},
        {kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, @YES, "PrioritizeSpeed=true"},
        {kVTCompressionPropertyKey_ExpectedFrameRate, @60, "ExpectedFrameRate=60"},
        {kVTCompressionPropertyKey_MaximumRealTimeFrameRate, @60, "MaximumRealTimeFrameRate=60"},
        {kVTCompressionPropertyKey_MaximizePowerEfficiency, @YES, "MaximizePowerEfficiency=true"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_H264_Baseline_AutoLevel, "ProfileLevel=H264_Baseline_Auto"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel, "ProfileLevel=H264_ConstrainedBaseline_Auto"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_H264_Main_AutoLevel, "ProfileLevel=H264_Main_Auto"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_H264_High_AutoLevel, "ProfileLevel=H264_High_Auto"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_HEVC_Main_AutoLevel, "ProfileLevel=HEVC_Main_Auto"},
        {kVTCompressionPropertyKey_ProfileLevel, (id)kVTProfileLevel_HEVC_Main10_AutoLevel, "ProfileLevel=HEVC_Main10_Auto"},
        {kVTCompressionPropertyKey_H264EntropyMode, (id)kVTH264EntropyMode_CAVLC, "H264EntropyMode=CAVLC"},
        {kVTCompressionPropertyKey_AllowOpenGOP, @NO, "AllowOpenGOP=false"},
        {kVTCompressionPropertyKey_AllowTemporalCompression, @NO, "AllowTemporalCompression=false"},
        {kVTCompressionPropertyKey_BaseLayerFrameRateFraction, @0.5, "BaseLayerFrameRateFraction=0.5"},
        {kVTCompressionPropertyKey_BaseLayerFrameRateFraction, @0.25, "BaseLayerFrameRateFraction=0.25"},
        {kVTCompressionPropertyKey_BaseLayerFrameRate, @15, "BaseLayerFrameRate=15"},
        {kVTCompressionPropertyKey_EnableLTR, @YES, "EnableLTR=true"},
        {kVTCompressionPropertyKey_MaxH264SliceBytes, @1200, "MaxH264SliceBytes=1200"},
        {kVTCompressionPropertyKey_ReferenceBufferCount, @1, "ReferenceBufferCount=1"},
        {kVTCompressionPropertyKey_SuggestedLookAheadFrameCount, @0, "SuggestedLookAheadFrameCount=0"},
        {kVTCompressionPropertyKey_ColorPrimaries, (id)kCVImageBufferColorPrimaries_ITU_R_2020, "ColorPrimaries=2020"},
        {kVTCompressionPropertyKey_TransferFunction, (id)kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ, "TransferFunction=PQ"},
        {kVTCompressionPropertyKey_HDRMetadataInsertionMode, (id)kVTHDRMetadataInsertionMode_Auto, "HDRMetadataInsertionMode=Auto"},
    };
    printf("%-44s", "property");
    for (int k = 0; k < NENC; k++) printf(" %-12s", ENCS[k].name);
    printf("\n");
    for (size_t i = 0; i < sizeof sets / sizeof sets[0]; i++) {
        printf("%-44s", sets[i].name);
        for (int k = 0; k < NENC; k++) {
            OSStatus st = try_set(ENCS[k], sets[i].key, sets[i].value, W, H);
            const char *n = st == noErr ? "ok" : st == kVTPropertyNotSupportedErr ? "NotSupported" : st == kVTPropertyReadOnlyErr ? "ReadOnly" : st == kVTParameterErr ? "ParameterErr" : vt_err_name(st);
            printf(" %-12s", n);
        }
        printf("\n");
    }
    printf("### latencyMode realtime: defaults read back from a fresh session\n");
    CFStringRef reads[] = { kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_MaxFrameDelayCount, kVTCompressionPropertyKey_ProfileLevel,
                            kVTCompressionPropertyKey_MaxKeyFrameInterval, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ExpectedFrameRate,
                            kVTCompressionPropertyKey_AllowOpenGOP, kVTCompressionPropertyKey_H264EntropyMode, kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                            kVTCompressionPropertyKey_BaseLayerFrameRateFraction, kVTCompressionPropertyKey_SupportsBaseFrameQP, CFSTR("NumberOfTemporalLayers"), CFSTR("InputQueueMaxCount") };
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        OSStatus st; VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, @[], NULL, &st, NULL, true);
        printf("defaults %-8s:", ENCS[k].name);
        for (size_t i = 0; i < sizeof reads / sizeof reads[0]; i++) {
            const char *v = prop_str(s, reads[i]);
            printf(" %s=%s", [[(NSString *)reads[i] stringByReplacingOccurrencesOfString:@"kVTCompressionPropertyKey_" withString:@""] UTF8String], strcmp(v, "kVTPropertyNotSupportedErr") == 0 ? "(unsupported)" : v);
        }
        printf("\n");
        close_session(s);
    }
    printf("### latencyMode realtime: GOP shape, 30 frames (K key, P referenced/unknown, p = IsDependedOnByOthers false)\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        bool hevc = ENCS[k].codec != 'avc1';
        Res a = run_case(ENCS[k], W, H, 30, 30, base_props(2000000), NV12, nil, nil, true);
        printf("gop %-8s default:           %s  layer=%s\n", ENCS[k].name, a.pattern, [layer_str(&a, hevc) UTF8String]);
        res_free(&a);
        Res n = run_case(ENCS[k], W, H, 30, 30, with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), NV12, nil, nil, true);
        printf("gop %-8s noReorder only:     %s  layer=%s\n", ENCS[k].name, n.pattern, [layer_str(&n, hevc) UTF8String]);
        res_free(&n);
        Res r = run_case(ENCS[k], W, H, 30, 30, with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES] ]), NV12, nil, nil, true);
        printf("gop %-8s RealTime only:      %s  layer=%s\n", ENCS[k].name, r.pattern, [layer_str(&r, hevc) UTF8String]);
        res_free(&r);
        Res b = run_case(ENCS[k], W, H, 30, 30, with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), NV12, nil, nil, true);
        printf("gop %-8s RealTime+noReorder: %s  layer=%s\n", ENCS[k].name, b.pattern, [layer_str(&b, hevc) UTF8String]);
        res_free(&b);
    }
    printf("### low-latency spec combined with hardware requirement\n");
    for (int c = 0; c < 2; c++) for (int hw = 0; hw < 2; hw++) @autoreleasepool {
        NSMutableDictionary *sp = enc_spec(hw ? ENC_HW : ENC_SW); sp[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        VTCompressionSessionRef s = NULL;
        OSStatus st = VTCompressionSessionCreate(NULL, W, H, c ? 'hvc1' : 'avc1', (CFDictionaryRef)sp, NULL, NULL, NULL, NULL, &s);
        printf("lowlatency %s + %s -> %s", c ? "hvc1" : "avc1", hw ? "RequireHardware" : "EnableHardware=false", vt_err_name(st));
        if (s) { printf(" encoderID=%s usingHW=%s", prop_str(s, kVTCompressionPropertyKey_EncoderID), prop_str(s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder)); close_session(s); }
        printf("\n");
    }
}
static void t_svc(void) {
    printf("\n### scalabilityMode: BaseLayerFrameRateFraction, 32 frames, RealTime + no reordering\n");
    double fr[] = {0.5, 0.25};
    for (int f = 0; f < 2; f++) for (int k = 0; k < NENC; k++) @autoreleasepool {
        bool hevc = ENCS[k].codec != 'avc1';
        OSStatus st = try_set(ENCS[k], kVTCompressionPropertyKey_BaseLayerFrameRateFraction, @(fr[f]), W, H);
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO], @[(id)kVTCompressionPropertyKey_BaseLayerFrameRateFraction, @(fr[f])] ]);
        Res a = run_case(ENCS[k], W, H, 32, 30, p, NV12, nil, nil, true);
        printf("svc %-8s fraction=%.2f set=%s pattern=%s %s=%s\n", ENCS[k].name, fr[f], vt_err_name(st), a.pattern, hevc ? "temporal_id" : "nal_ref_idc", [layer_str(&a, hevc) UTF8String]);
        // print the temporal-level attachment and hvcC numTemporalLayers when present
        for (int i = 0; i < a.c.count && i < 1; i++) {
            OutRec *o = &a.c.recs[i]; if (!o->sbuf) continue;
            NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(CMSampleBufferGetFormatDescription(o->sbuf));
            NSData *hv = ext[(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms][@"hvcC"];
            if (hv.length >= 23) { const uint8_t *q = hv.bytes; printf("     hvcC numTemporalLayers=%d temporalIdNested=%d\n", (q[21] >> 3) & 7, (q[21] >> 2) & 1); }
        }
        int tl_seen = 0; for (int i = 0; i < a.c.count; i++) if (a.c.recs[i].temporal_level >= 0) tl_seen++;
        if (tl_seen) { printf("     HEVCTemporalLevelInfo attachment present on %d outputs; levels=", tl_seen); for (int i = 0; i < a.c.count; i++) printf("%d", a.c.recs[i].temporal_level); printf("\n"); }
        res_free(&a);
    }
    printf("### HEVC hardware: BaseLayerFrameRate=15 at ExpectedFrameRate=30 (hierarchical key from 10.13)\n");
    @autoreleasepool {
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO], @[(id)kVTCompressionPropertyKey_BaseLayerFrameRate, @15] ]);
        Res a = run_case(ENCS[2], W, H, 32, 30, p, NV12, nil, nil, false);
        printf("svc hevc-hw BaseLayerFrameRate=15 pattern=%s temporal_id=%s levels=", a.pattern, [layer_str(&a, true) UTF8String]);
        for (int i = 0; i < a.c.count; i++) printf("%d", a.c.recs[i].temporal_level);
        printf("\n");
        res_free(&a);
    }
}
static void t_keyframe(void) {
    printf("\n### per-frame keyFrame: ForceKeyFrame on source frame 20 of 40 (MaxKeyFrameInterval 600)\n");
    for (int reorder = 0; reorder < 2; reorder++) for (int k = 0; k < NENC; k++) @autoreleasepool {
        if (reorder && ENCS[k].ll) continue;
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, reorder ? @YES : @NO] ]);
        Res a = run_case(ENCS[k], W, H, 40, 30, p, NV12, ^NSDictionary *(int i) { return i == 20 ? @{(id)kVTEncodeFrameOptionKey_ForceKeyFrame: @YES} : nil; }, nil, true);
        int pos20 = -1, pos19 = -1; bool key20 = false;
        for (int i = 0; i < a.c.count; i++) { if (a.c.recs[i].src_index == 20) { pos20 = i; key20 = is_key(&a.c.recs[i]); } if (a.c.recs[i].src_index == 19) pos19 = i; }
        int after_key = 0; // outputs after the forced key frame (in output order) whose pts is earlier than it
        if (pos20 >= 0) for (int i = pos20 + 1; i < a.c.count; i++) if (a.c.recs[i].src_index < 20) after_key++;
        bool hevc = ENCS[k].codec != 'avc1'; int sync_nal = -1;
        if (pos20 >= 0 && a.c.recs[pos20].sbuf) { NSData *d = sample_bytes(a.c.recs[pos20].sbuf); int t[16], tid[16]; size_t sz[16]; bool ok; int n = walk_nals(d.bytes, d.length, 4, hevc, t, tid, sz, 16, &ok); for (int j = 0; j < n && j < 16; j++) if (hevc ? t[j] < 32 : (t[j] >= 1 && t[j] <= 5)) { sync_nal = t[j]; break; } }
        printf("forcekey %-8s reorder=%d: src20 is_key=%d (VCL nal_type=%d) output position of src20=%d, of src19=%d; outputs after it with earlier pts=%d; keys at src=[%s] pattern=%s\n",
               ENCS[k].name, reorder, key20, sync_nal, pos20, pos19, after_key, [keys_str(&a) UTF8String], a.pattern);
        res_free(&a);
    }
    printf("### HEVC key-frame NAL types with reordering, MaxKeyFrameInterval=12, AllowOpenGOP default vs false (36 frames)\n");
    for (int og = 0; og < 2; og++) for (int k = 2; k <= 3; k++) @autoreleasepool {
        NSMutableArray *p = [NSMutableArray arrayWithArray:@[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @12], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_AverageBitRate, @2000000], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @YES] ]];
        if (og) [p addObject:@[(id)kVTCompressionPropertyKey_AllowOpenGOP, @NO]];
        Res a = run_case(ENCS[k], W, H, 36, 30, p, NV12, nil, nil, false);
        int idr_w = count_nal_type(&a, true, 19, NULL), idr_n = count_nal_type(&a, true, 20, NULL), cra = count_nal_type(&a, true, 21, NULL), rasl = count_nal_type(&a, true, 8, NULL) + count_nal_type(&a, true, 9, NULL), radl = count_nal_type(&a, true, 6, NULL) + count_nal_type(&a, true, 7, NULL);
        printf("opengop %-8s AllowOpenGOP=%s: IDR_W_RADL=%d IDR_N_LP=%d CRA=%d RASL=%d RADL=%d keys at src=[%s] pattern=%s\n", ENCS[k].name, og ? "false" : "default", idr_w, idr_n, cra, rasl, radl, [keys_str(&a) UTF8String], a.pattern);
        res_free(&a);
    }
}
static void t_midsession(void) {
    g_temporal_noise = 10; g_ring_n = 120;
    printf("\n### mid-session bitrate change: AverageBitRate 4 Mbps -> 500 kbps set before frame 60 of 120 (no CompleteFrames, no ForceKeyFrame)\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        __block OSStatus setst = 1;
        NSArray *p = with(base_props(4000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]);
        Res a = run_case(ENCS[k], W, H, 120, 30, p, NV12, nil, ^(VTCompressionSessionRef s, int i, CVPixelBufferRef *ov) { if (i == 60) setst = VTSessionSetProperty(s, kVTCompressionPropertyKey_AverageBitRate, (CFTypeRef)@500000); }, true);
        double b0 = 0, b1 = 0; int n0 = 0, n1 = 0; int fdchg = 0; CMFormatDescriptionRef fd0 = NULL;
        for (int i = 0; i < a.c.count; i++) { OutRec *o = &a.c.recs[i]; if (!o->sbuf) continue;
            CMFormatDescriptionRef fd = CMSampleBufferGetFormatDescription(o->sbuf); if (!fd0) fd0 = fd; else if (!CFEqual(fd, fd0)) fdchg++;
            if (o->src_index >= 20 && o->src_index < 60) { b0 += o->bytes; n0++; } if (o->src_index >= 80) { b1 += o->bytes; n1++; } }
        printf("midbitrate %-8s set=%s keys at src=[%s] avg bytes/frame src20-59=%.0f (%.0f kbps) src80-119=%.0f (%.0f kbps) out=%d dropped=%d formatDescChanged=%d\n", ENCS[k].name, vt_err_name(setst), [keys_str(&a) UTF8String],
               n0 ? b0 / n0 : 0, n0 ? b0 / n0 * 8 * 30 / 1000 : 0, n1 ? b1 / n1 : 0, n1 ? b1 / n1 * 8 * 30 / 1000 : 0, a.nout, a.ndropped, fdchg);
        res_free(&a);
    }
    printf("### mid-session framerate change: ExpectedFrameRate 30 -> 15 set before frame 60; frames 60.. submitted with 1/15 s spacing\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        __block OSStatus setst = 1;
        Res res; memset(&res, 0, sizeof res); collector_init(&res.c, true);
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]);
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, p, &res.c, &res.create, &res.nfail, true);
        FrameRing ring = ring_make(W, H, NV12, true, 12);
        for (int i = 0; i < 90; i++) {
            if (i == 60) setst = VTSessionSetProperty(s, kVTCompressionPropertyKey_ExpectedFrameRate, (CFTypeRef)@15);
            CMTime pts = i < 60 ? CMTimeMake(i, 30) : CMTimeMake(60 + (i - 60) * 2, 30);
            VTCompressionSessionEncodeFrame(s, ring_at(&ring, i), pts, i < 60 ? CMTimeMake(1, 30) : CMTimeMake(2, 30), NULL, (void *)(intptr_t)i, NULL);
        }
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid); close_session(s); ring_free(&ring);
        analyse(&res, false, 30, 90);
        double b0 = 0, b1 = 0; int n0 = 0, n1 = 0;
        for (int i = 0; i < res.c.count; i++) { OutRec *o = &res.c.recs[i]; if (!o->sbuf) continue; if (o->src_index >= 20 && o->src_index < 60) { b0 += o->bytes; n0++; } if (o->src_index >= 70) { b1 += o->bytes; n1++; } }
        printf("midframerate %-8s set=%s keys at src=[%s] avg bytes/frame at 30fps=%.0f (%.0f kbps), at 15fps=%.0f (%.0f kbps) out=%d dropped=%d\n", ENCS[k].name, vt_err_name(setst), [keys_str(&res) UTF8String],
               n0 ? b0 / n0 : 0, n0 ? b0 / n0 * 8 * 30 / 1000 : 0, n1 ? b1 / n1 : 0, n1 ? b1 / n1 * 8 * 15 / 1000 : 0, res.nout, res.ndropped);
        res_free(&res);
    }
    printf("### mid-session resolution change: session created 1280x720, frames 30.. are 640x360 buffers\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        Res res; memset(&res, 0, sizeof res); collector_init(&res.c, true);
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), &res.c, &res.create, &res.nfail, true);
        FrameRing big = ring_make(W, H, NV12, true, 4), small = ring_make(640, 360, NV12, true, 4);
        OSStatus firstErr = noErr; int errAt = -1;
        for (int i = 0; i < 60; i++) {
            OSStatus r = encode_idx(s, ring_at(i < 30 ? &big : &small, i), i, 30, nil, NULL);
            if (r != noErr && firstErr == noErr) { firstErr = r; errAt = i; }
        }
        OSStatus cs = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        analyse(&res, false, 30, 60);
        int dimsChanged = 0; CMVideoDimensions last = {0, 0}; OSStatus cbErr = noErr;
        for (int i = 0; i < res.c.count; i++) { OutRec *o = &res.c.recs[i]; if (o->status != noErr && cbErr == noErr) cbErr = o->status; if (!o->sbuf) continue; CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(CMSampleBufferGetFormatDescription(o->sbuf)); if (last.width && (d.width != last.width || d.height != last.height)) dimsChanged++; last = d; }
        printf("midresolution %-8s EncodeFrame firstErr=%s at frame %d; callback firstErr=%s; CompleteFrames=%s; outputs=%d; output dims changed=%d (last %dx%d); keys at src=[%s]\n", ENCS[k].name, vt_err_name(firstErr), errAt, vt_err_name(cbErr), vt_err_name(cs), res.nout, dimsChanged, last.width, last.height, [keys_str(&res) UTF8String]);
        close_session(s); ring_free(&big); ring_free(&small); res_free(&res);
    }
    g_temporal_noise = 0; g_ring_n = 12;
}
static void t_alpha(void) {
    printf("\n### alpha: HEVC with alpha ('muxa'), 640x360, 20 frames\n");
    OSType fmts[] = { kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8VideoRange_8A_TriPlanar, NV12 };
    for (int hw = 1; hw >= 0; hw--) for (int f = 0; f < 3; f++) @autoreleasepool {
        Enc e = { hw ? "muxa-hw" : "muxa-sw", 'muxa', hw ? ENC_HW : ENC_SW, false };
        NSArray *p = with(base_props(1500000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO], @[(id)kVTCompressionPropertyKey_TargetQualityForAlpha, @0.75], @[(id)kVTCompressionPropertyKey_AlphaChannelMode, (id)kVTAlphaChannelMode_StraightAlpha] ]);
        Res a = run_case(e, 640, 360, 20, 30, p, fmts[f], nil, nil, false);
        int layer1 = 0; count_nal_type(&a, true, 1, &layer1);
        printf("alpha %-8s input=%s create=%s out=%d err=%d kbps=%.0f NALs with nuh_layer_id!=0: %d", e.name, fcc(fmts[f]), vt_err_name(a.create), a.nout, a.nerr, a.kbps, layer1);
        for (int i = 0; i < a.c.count; i++) { OutRec *o = &a.c.recs[i]; if (!o->sbuf) continue;
            CMFormatDescriptionRef fd = CMSampleBufferGetFormatDescription(o->sbuf); NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(fd);
            size_t cnt = 0; int nl = 0; CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fd, 0, NULL, NULL, &cnt, &nl);
            printf(" | subtype=%s ContainsAlphaChannel=%s AlphaChannelMode=%s paramSets=%zu atoms=%s", fcc(CMFormatDescriptionGetMediaSubType(fd)),
                   [[ext[(id)kCMFormatDescriptionExtension_ContainsAlphaChannel] description] UTF8String], [[ext[(id)kCMFormatDescriptionExtension_AlphaChannelMode] description] UTF8String], cnt,
                   [[[ext[(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms] allKeys] componentsJoinedByString:@","] UTF8String]);
            break; }
        printf("\n");
        res_free(&a);
    }
    printf("### alpha: plain 'hvc1' / 'avc1' session fed BGRA with alpha (is alpha silently dropped?)\n");
    for (int k = 0; k < 4; k++) @autoreleasepool {
        Res a = run_case(ENCS[k], 640, 360, 10, 30, base_props(1000000), kCVPixelFormatType_32BGRA, nil, nil, false);
        int layer1 = 0; if (ENCS[k].codec != 'avc1') count_nal_type(&a, true, 1, &layer1);
        printf("alpha-plain %-8s out=%d err=%d layer1 NALs=%d\n", ENCS[k].name, a.nout, a.nerr, layer1);
        res_free(&a);
    }
}

static void t_misc(void) {
    printf("\n### misc A: BaseLayerFrameRateFraction values on the low-latency encoders (first callback status, layer pattern)\n");
    double fr[] = {1.0, 0.75, 0.6, 0.5, 0.4, 0.34, 0.25, 0.125};
    for (int k = 4; k < NENC; k++) for (size_t f = 0; f < sizeof fr / sizeof fr[0]; f++) @autoreleasepool {
        bool hevc = ENCS[k].codec != 'avc1';
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_BaseLayerFrameRateFraction, @(fr[f])] ]);
        Res a = run_case(ENCS[k], W, H, 24, 30, p, NV12, nil, nil, true);
        OSStatus first = noErr; for (int i = 0; i < a.c.count; i++) if (a.c.recs[i].status != noErr) { first = a.c.recs[i].status; break; }
        printf("svcfrac %-8s fraction=%.3f out=%d err=%d firstErr=%s pattern=%s layer=%s\n", ENCS[k].name, fr[f], a.nout, a.nerr, vt_err_name(first), a.pattern, [layer_str(&a, hevc) UTF8String]);
        res_free(&a);
    }
    printf("### misc B: undocumented key \"NumberOfTemporalLayers\" (listed by the low-latency encoders; NOT in any public header)\n");
    for (int k = 4; k < NENC; k++) for (int nl = 2; nl <= 3; nl++) @autoreleasepool {
        bool hevc = ENCS[k].codec != 'avc1';
        OSStatus st = try_set(ENCS[k], CFSTR("NumberOfTemporalLayers"), @(nl), W, H);
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[@"NumberOfTemporalLayers", @(nl)] ]);
        Res a = run_case(ENCS[k], W, H, 24, 30, p, NV12, nil, nil, true);
        printf("ntl %-8s NumberOfTemporalLayers=%d set=%s out=%d err=%d pattern=%s layer=%s\n", ENCS[k].name, nl, vt_err_name(st), a.nout, a.nerr, a.pattern, [layer_str(&a, hevc) UTF8String]);
        res_free(&a);
    }
    printf("### misc C: Quality on the HEVC software encoder, alone and after ExpectedFrameRate\n");
    @autoreleasepool {
        OSStatus st; VTCompressionSessionRef s = open_session(W, H, 'hvc1', enc_spec(ENC_SW), nil, @[], NULL, &st, NULL, true);
        OSStatus a = VTSessionSetProperty(s, kVTCompressionPropertyKey_Quality, (CFTypeRef)@0.3);
        OSStatus b = VTSessionSetProperty(s, kVTCompressionPropertyKey_Quality, (CFTypeRef)@0.5f);
        OSStatus c = VTSessionSetProperty(s, kVTCompressionPropertyKey_ExpectedFrameRate, (CFTypeRef)@30);
        OSStatus d = VTSessionSetProperty(s, kVTCompressionPropertyKey_Quality, (CFTypeRef)@0.3);
        printf("hevc-sw Quality=0.3 (double) -> %s ; Quality=0.5 (float) -> %s ; ExpectedFrameRate -> %s ; Quality=0.3 again -> %s ; read back=%s\n", vt_err_name(a), vt_err_name(b), vt_err_name(c), vt_err_name(d), prop_str(s, kVTCompressionPropertyKey_Quality));
        close_session(s);
    }
    printf("### misc D: per-frame QP on the non-low-latency hardware encoders by changing Min/MaxAllowedFrameQP between frames (frames 0-29 QP 22, 30-59 QP 38)\n");
    for (int k = 0; k < 4; k += 2) @autoreleasepool {
        __block OSStatus s1 = 1, s2 = 1;
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO], @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_MinAllowedFrameQP, @22], @[(id)kVTCompressionPropertyKey_MaxAllowedFrameQP, @22] ]);
        Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, nil, ^(VTCompressionSessionRef s, int i, CVPixelBufferRef *ov) { if (i == 30) { s1 = VTSessionSetProperty(s, kVTCompressionPropertyKey_MaxAllowedFrameQP, (CFTypeRef)@38); s2 = VTSessionSetProperty(s, kVTCompressionPropertyKey_MinAllowedFrameQP, (CFTypeRef)@38); } }, true);
        double b0 = 0, b1 = 0; int n0 = 0, n1 = 0;
        for (int i = 0; i < a.c.count; i++) { OutRec *o = &a.c.recs[i]; if (!o->sbuf) continue; if (o->src_index >= 5 && o->src_index < 30) { b0 += o->bytes; n0++; } if (o->src_index >= 35) { b1 += o->bytes; n1++; } }
        printf("qpstep %-8s setMax=%s setMin=%s avg bytes/frame at QP22=%.0f at QP38=%.0f keys at src=[%s] out=%d\n", ENCS[k].name, vt_err_name(s1), vt_err_name(s2), n0 ? b0 / n0 : 0, n1 ? b1 / n1 : 0, [keys_str(&a) UTF8String], a.nout);
        res_free(&a);
    }
    for (int k = 0; k < 4; k += 2) for (int qp = 22; qp <= 38; qp += 16) @autoreleasepool {
        NSArray *p = with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO], @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_MinAllowedFrameQP, @(qp)], @[(id)kVTCompressionPropertyKey_MaxAllowedFrameQP, @(qp)] ]);
        Res a = run_case(ENCS[k], W, H, 60, 30, p, NV12, nil, nil, true);
        printf("qpfixed %-8s RealTime+noReorder, Min=Max=%d for the whole session -> %.0f kbps\n", ENCS[k].name, qp, a.kbps);
        res_free(&a);
    }
    printf("### misc E: AllowTemporalCompression=false (all key frames) and MaxKeyFrameInterval=1\n");
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        Res a = run_case(ENCS[k], W, H, 12, 30, with(base_props(2000000), @[ @[(id)kVTCompressionPropertyKey_AllowTemporalCompression, @NO] ]), NV12, nil, nil, true);
        Res b = run_case(ENCS[k], W, H, 12, 30, @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @1], @[(id)kVTCompressionPropertyKey_AverageBitRate, @2000000] ], NV12, nil, nil, true);
        printf("intra %-8s AllowTemporalCompression=false pattern=%s ; MaxKeyFrameInterval=1 pattern=%s\n", ENCS[k].name, a.pattern, b.pattern);
        res_free(&a); res_free(&b);
    }
}

int main(int argc, char **argv) {
    struct { const char *name; void (*fn)(void); } tests[] = { {"bitrate", t_bitrate}, {"cbr", t_cbr}, {"vbr", t_vbr}, {"quantizer", t_quantizer}, {"realtime", t_realtime}, {"svc", t_svc}, {"keyframe", t_keyframe}, {"midsession", t_midsession}, {"alpha", t_alpha}, {"misc", t_misc} };
    for (size_t i = 0; i < sizeof tests / sizeof tests[0]; i++) {
        bool run = argc == 1;
        for (int a = 1; a < argc; a++) if (strcmp(argv[a], tests[i].name) == 0) run = true;
        if (run) { double t0 = now_s(); tests[i].fn(); printf("(test %s took %.1f s)\n", tests[i].name, now_s() - t0); fflush(stdout); }
    }
    return 0;
}
