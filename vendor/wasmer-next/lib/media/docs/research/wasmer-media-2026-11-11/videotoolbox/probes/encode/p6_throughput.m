// Probe 6: throughput and CPU.
// Usage: p6_throughput WIDTH HEIGHT FPS BITRATE   e.g.  p6_throughput 1920 1080 30 6000000
// For each of h264/hevc x hw/sw/low-latency x {realtime, quality} preset:
//   (A) unpaced: max frames per second and CPU-milliseconds per frame
//   (B) paced at FPS for ~3 s: CPU as a percentage of one core
// CPU = this process (user+system) + the VTEncoderXPCService instance(s) serving this process
// (software encoders run there; see xpc_snapshot in vtcommon.h). Kernel/hardware time of the media engine is not visible to an
// unprivileged process and is NOT included.
#import "vtcommon.h"

typedef struct { const char *name; CMVideoCodecType codec; int kind; bool ll; } Enc;
static Enc ENCS[] = {
    {"h264-hw", 'avc1', ENC_HW, false}, {"hevc-hw", 'hvc1', ENC_HW, false},
    {"h264-ll", 'avc1', ENC_ANY, true}, {"hevc-ll", 'hvc1', ENC_ANY, true},
    {"h264-sw", 'avc1', ENC_SW, false}, {"hevc-sw", 'hvc1', ENC_SW, false},
};
enum { NENC = 6 };
static NSDictionary *spec_for(Enc e) {
    NSMutableDictionary *d = enc_spec((EncKind)e.kind);
    if (e.ll) d[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
    return d;
}

typedef struct { int out, dropped, err; double wall, self_cpu, xpc_cpu; size_t bytes; } Perf;
static Perf run(Enc e, int w, int h, int fps, int bitrate, bool realtime, FrameRing *ring, int n, bool paced) {
    Perf p; memset(&p, 0, sizeof p);
    Collector c; collector_init(&c, false);
    NSMutableArray *props = [NSMutableArray arrayWithArray:@[
        @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @(fps)], @[(id)kVTCompressionPropertyKey_AverageBitRate, @(bitrate)],
        @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @(fps * 10)], @[(id)kVTCompressionPropertyKey_RealTime, realtime ? @YES : @NO],
        @[(id)kVTCompressionPropertyKey_AllowFrameReordering, realtime ? @NO : @YES] ]];
    OSStatus st; int nf;
    VTCompressionSessionRef s = open_session(w, h, e.codec, spec_for(e), nil, props, &c, &st, &nf, true);
    if (!s) { p.err = -1; return p; }
    if (realtime) VTSessionSetProperty(s, kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, kCFBooleanTrue); // ignored where unsupported
    VTCompressionSessionPrepareToEncodeFrames(s);
    for (int i = 0; i < 3; i++) VTCompressionSessionEncodeFrame(s, ring_at(ring, i), CMTimeMake(i, fps), CMTimeMake(1, fps), NULL, (void *)(intptr_t)i, NULL);
    VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    int base = collector_count(&c);
    int nx; XpcSnap x0 = xpc_snapshot(); double c0 = self_cpu_s(), t0 = now_s();
    for (int i = 3; i < 3 + n; i++) {
        if (paced) { double due = t0 + (double)(i - 3) / fps, d = due - now_s(); if (d > 0) usleep((useconds_t)(d * 1e6)); }
        VTCompressionSessionEncodeFrame(s, ring_at(ring, i), CMTimeMake(i, fps), CMTimeMake(1, fps), NULL, (void *)(intptr_t)i, NULL);
    }
    VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
    p.wall = now_s() - t0; p.self_cpu = self_cpu_s() - c0; p.xpc_cpu = xpc_delta(&x0, &nx);
    for (int i = base; i < c.count; i++) { if (c.recs[i].status != noErr) p.err++; else if (c.recs[i].bytes == 0 || (c.recs[i].flags & kVTEncodeInfo_FrameDropped)) p.dropped++; else { p.out++; p.bytes += c.recs[i].bytes; } }
    close_session(s); collector_free(&c);
    return p;
}

int main(int argc, char **argv) {
    if (argc < 5) { fprintf(stderr, "usage: %s W H FPS BITRATE\n", argv[0]); return 2; }
    int W = atoi(argv[1]), H = atoi(argv[2]), FPS = atoi(argv[3]), BR = atoi(argv[4]);
    g_temporal_noise = 4;
    double tg = now_s();
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 12);
    printf("### throughput %dx%d @ %d fps target, %d bit/s, NV12 IOSurface input, 12 distinct frames (+-4 luma noise) in ping-pong order (frame generation %.1f s, not measured)\n", W, H, FPS, BR, now_s() - tg);
    double la[3] = {0}; getloadavg(la, 3);
    printf("    machine load average at start (1/5/15 min): %.2f %.2f %.2f  (18 cores; anything well above ~2 means other work was competing for CPU)\n", la[0], la[1], la[2]);
    printf("%-8s %-8s | unpaced: frames   fps   x-realtime  cpu-ms/frame(self+xpc)  kbps | paced %d fps: frames wall-s  CPU%%-of-one-core (self + xpc)  dropped\n", "encoder", "preset", FPS);
    double mpix = (double)W * H / 1e6;
    for (int k = 0; k < NENC; k++) for (int rt = 1; rt >= 0; rt--) @autoreleasepool {
        if (ENCS[k].ll && !rt) continue;
        bool sw = ENCS[k].kind == ENC_SW, hevc = ENCS[k].codec != 'avc1';
        // frame budget so that one invocation stays well under two minutes
        int n_unpaced = !sw ? 240 : (!hevc ? (int)(240 / mpix) : (int)fmax(6, 24 / mpix));
        if (!sw && mpix > 4) n_unpaced = 120;
        Perf a = run(ENCS[k], W, H, FPS, BR, rt, &ring, n_unpaced, false);
        double fps = a.wall > 0 ? a.out / a.wall : 0;
        printf("%-8s %-8s |          %4d  %7.1f  %6.2fx     %7.2f (%.2f + %.2f)   %6.0f |", ENCS[k].name, rt ? "realtime" : "quality", a.out, fps, fps / FPS,
               a.out ? (a.self_cpu + a.xpc_cpu) * 1000 / a.out : 0, a.out ? a.self_cpu * 1000 / a.out : 0, a.out ? a.xpc_cpu * 1000 / a.out : 0, a.bytes * 8.0 / ((double)n_unpaced / FPS) / 1000);
        if (a.err) printf(" [errors=%d]", a.err);
        fflush(stdout);
        if (fps >= FPS * 1.05) {
            int n = FPS * 3;
            Perf b = run(ENCS[k], W, H, FPS, BR, rt, &ring, n, true);
            printf("              %4d  %5.2f   %6.1f%% (%.1f%% + %.1f%%)  %d\n", b.out, b.wall, (b.self_cpu + b.xpc_cpu) / b.wall * 100, b.self_cpu / b.wall * 100, b.xpc_cpu / b.wall * 100, b.dropped);
        } else printf("              not run: encoder is slower than %d fps here\n", FPS);
        fflush(stdout);
    }
    getloadavg(la, 3); printf("    machine load average at end: %.2f %.2f %.2f\n", la[0], la[1], la[2]);
    int nx; XpcSnap sn = xpc_snapshot(); (void)xpc_delta(&sn, &nx);
    printf("(xpc accounting: per-client filter %s; VTEncoderXPCService instances attributed to this process at exit: %d)\n", g_xpc_filter_ok ? "active" : "UNAVAILABLE - all instances on the machine were summed", nx);
    ring_free(&ring);
    return 0;
}
