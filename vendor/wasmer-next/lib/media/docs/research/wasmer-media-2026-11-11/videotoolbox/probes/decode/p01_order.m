// p01_order.m - output order, callback thread, serialization and drain behaviour per decode-flag combination.
// usage: p01_order <stream.vts> [nsamples=32] [callback_sleep_ms=1] [idle_ms_before_finish=300] [sw]
//   sw = forbid the hardware decoder (kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder = false)
#import "vtp.h"
#import <stdatomic.h>

typedef struct {
    int idx;              // sourceFrameRefCon = index in decode order
    int64_t pts;
    OSStatus status;
    uint32_t info;
    uint64_t tid;
    char tname[64], qlabel[64];
    double t;
    int inCall;           // index of the DecodeFrame call the submitting thread was inside (-1 = none)
    int hasImage;
} Out;

static Out gOuts[1024];
static atomic_int gN, gActive, gMaxActive, gInCall = -1;
static int gSleepMs = 1, gIdleMs = 300, gSW = 0;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    int a = atomic_fetch_add(&gActive, 1) + 1;
    int m = atomic_load(&gMaxActive);
    while (a > m && !atomic_compare_exchange_weak(&gMaxActive, &m, a)) {}
    int n = atomic_fetch_add(&gN, 1);
    Out *o = &gOuts[n];
    o->idx = (int)(intptr_t)frame; o->pts = pts.value; o->status = status; o->info = info; o->tid = vtp_tid();
    snprintf(o->tname, sizeof o->tname, "%s", vtp_tname());
    snprintf(o->qlabel, sizeof o->qlabel, "%s", vtp_qlabel());
    o->t = vtp_now(); o->inCall = atomic_load(&gInCall); o->hasImage = img != NULL;
    if (gSleepMs) usleep(gSleepMs * 1000);
    atomic_fetch_sub(&gActive, 1);
}

static void run(VTPStream *s, uint32_t n, VTDecodeFrameFlags flags, const char *label) {
    atomic_store(&gN, 0); atomic_store(&gActive, 0); atomic_store(&gMaxActive, 0);
    CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
    VTDecompressionSessionRef ses = NULL;
    NSDictionary *spec = gSW ? @{(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: @NO} : nil;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses);
    if (st) { printf("[%s] create failed %d\n", label, (int)st); return; }
    CFTypeRef hw = NULL;
    VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
    printf("\n== %s %s flags=0x%x usingHW=%s main tid=%llu name=%s ==\n", vtp_4cc(s->codec), label, (unsigned)flags, hw == kCFBooleanTrue ? "yes" : "no", vtp_tid(), vtp_tname());
    double t0 = vtp_now(), maxCall = 0;
    int duringCall = 0, asyncInfo = 0, maxBeing = 0;
    for (uint32_t i = 0; i < n; i++) {
        CMSampleBufferRef sb = vtp_sample(s, i, fmt);
        VTDecodeInfoFlags info = 0;
        int before = atomic_load(&gN);
        double c0 = vtp_now();
        atomic_store(&gInCall, (int)i);
        st = VTDecompressionSessionDecodeFrame(ses, sb, flags, (void *)(intptr_t)i, &info);
        atomic_store(&gInCall, -1);
        double c1 = vtp_now();
        if (c1 - c0 > maxCall) maxCall = c1 - c0;
        duringCall += atomic_load(&gN) - before;
        if (info & kVTDecodeInfo_Asynchronous) asyncInfo++;
        if (st) printf("  decode[%u] -> %d\n", i, (int)st);
        CFTypeRef nb = NULL;
        if (VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_NumberOfFramesBeingDecoded, NULL, &nb) == 0 && nb) { int v = [(__bridge NSNumber *)nb intValue]; if (v > maxBeing) maxBeing = v; CFRelease(nb); }
        CFRelease(sb);
    }
    double tFed = vtp_now();
    int atFed = atomic_load(&gN);
    if (gIdleMs) usleep(gIdleMs * 1000);
    int afterIdle = atomic_load(&gN);
    double f0 = vtp_now();
    OSStatus fs = VTDecompressionSessionFinishDelayedFrames(ses);
    double f1 = vtp_now();
    int afterFinish = atomic_load(&gN);
    OSStatus ws = VTDecompressionSessionWaitForAsynchronousFrames(ses);
    double f2 = vtp_now();
    int afterWait = atomic_load(&gN);

    printf("  fed %u samples in %.1f ms (longest DecodeFrame call %.2f ms); infoFlagsOut had Asynchronous on %d calls; max NumberOfFramesBeingDecoded seen %d\n", n, (tFed - t0) * 1e3, maxCall * 1e3, asyncInfo, maxBeing);
    printf("  callbacks: %d ran before their DecodeFrame-loop iteration returned; %d by end of feed; %d after %d ms idle; %d after FinishDelayedFrames (returned %d in %.2f ms); %d after WaitForAsynchronousFrames (returned %d in %.2f ms)\n",
           duringCall, atFed, afterIdle, gIdleMs, afterFinish, (int)fs, (f1 - f0) * 1e3, afterWait, (int)ws, (f2 - f1) * 1e3);
    int total = afterWait;
    printf("  decode order pts:  ");
    for (uint32_t i = 0; i < n; i++) printf(" %lld", s->samples[i].pts / 1000);
    printf("\n  callback order pts:");
    int monotonic = 1, sameAsDecode = 1, depth = 0, onMain = 0, inOwnCall = 0, errs = 0, asyncCb = 0;
    for (int i = 0; i < total; i++) {
        printf(" %lld", gOuts[i].pts / 1000);
        if (i && gOuts[i].pts < gOuts[i - 1].pts) monotonic = 0;
        if (gOuts[i].idx != i) sameAsDecode = 0;
        int c = 0;
        for (int j = 0; j < i; j++) if (gOuts[j].pts > gOuts[i].pts) c++;
        if (c > depth) depth = c;
        if (gOuts[i].tid == vtp_tid()) onMain++;
        if (gOuts[i].inCall == gOuts[i].idx) inOwnCall++;
        if (gOuts[i].status) errs++;
        if (gOuts[i].info & kVTDecodeInfo_Asynchronous) asyncCb++;
    }
    printf("\n  presentation order: %s; equals decode order: %s; reorder depth a host needs for this output: %d\n", monotonic ? "YES" : "NO", sameAsDecode ? "YES" : "NO", depth);
    printf("  callbacks on the submitting thread: %d/%d; delivered while the same frame's DecodeFrame call was still on the stack: %d/%d; errors: %d; callback infoFlags Asynchronous: %d/%d; max concurrent callbacks: %d (callback sleeps %d ms)\n",
           onMain, total, inOwnCall, total, errs, asyncCb, total, atomic_load(&gMaxActive), gSleepMs);
    // distinct callback threads
    printf("  callback threads:");
    for (int i = 0; i < total; i++) {
        int seen = 0;
        for (int j = 0; j < i; j++) if (gOuts[j].tid == gOuts[i].tid) seen = 1;
        if (!seen) { int cnt = 0; for (int j = 0; j < total; j++) if (gOuts[j].tid == gOuts[i].tid) cnt++; printf(" [tid=%llu name=\"%s\" queue=\"%s\" x%d]", gOuts[i].tid, gOuts[i].tname, gOuts[i].qlabel, cnt); }
    }
    printf("\n  first callbacks (idx:pts:info:inCall):");
    for (int i = 0; i < total && i < 10; i++) printf(" %d:%lld:0x%x:%d", gOuts[i].idx, gOuts[i].pts / 1000, gOuts[i].info, gOuts[i].inCall);
    printf("\n");
    VTDecompressionSessionInvalidate(ses);
    CFRelease(ses);
    CFRelease(fmt);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return 2;
        VTPStream *s = vtp_load(argv[1]);
        uint32_t n = argc > 2 ? (uint32_t)atoi(argv[2]) : 32;
        if (argc > 3) gSleepMs = atoi(argv[3]);
        if (argc > 4) gIdleMs = atoi(argv[4]);
        if (argc > 5 && !strcmp(argv[5], "sw")) gSW = 1;
        if (n > s->nsamples) n = s->nsamples;
        printf("stream %s %s %dx%d, %u of %u samples\n", argv[1], vtp_4cc(s->codec), s->width, s->height, n, s->nsamples);
        run(s, n, 0, "sync");
        run(s, n, kVTDecodeFrame_EnableAsynchronousDecompression, "async");
        run(s, n, kVTDecodeFrame_EnableTemporalProcessing, "temporal");
        run(s, n, kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing, "async+temporal");
    }
    return 0;
}
