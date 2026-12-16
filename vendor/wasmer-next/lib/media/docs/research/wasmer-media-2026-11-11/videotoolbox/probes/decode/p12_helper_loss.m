// p12_helper_loss.m - what a client sees when its decoder helper process dies (the nearest testable stand-in for
// "session invalidated": sleep/wake and GPU switches cannot be provoked here).
// Kills ONLY the VTDecoderXPCService instance that launchd started for this probe (same user, no privileges), and only if
// it can be identified unambiguously: exactly one helper that did not exist before our first session and started within 2 s.
// Every VideoToolbox call after the kill runs under a 5 s watchdog, and alarm(60) ends the process whatever happens.
// usage: p12_helper_loss <stream.vts>
#import "vtp.h"
#import "vtp_proc.h"
#import <signal.h>
#import <stdatomic.h>

typedef struct { int idx; OSStatus status; uint32_t info; int hasImage; } Out;
static Out gOuts[1024];
static atomic_int gN;
static CVImageBufferRef gKeep;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    int n = atomic_fetch_add(&gN, 1);
    gOuts[n & 1023] = (Out){(int)(intptr_t)frame, status, info, img != NULL};
    if (img && !gKeep) gKeep = CVPixelBufferRetain(img);
}

// Run a block on another thread; returns 1 if it finished within `sec` seconds.
static int within(double sec, dispatch_block_t b) {
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{ b(); dispatch_semaphore_signal(done); });
    return dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(sec * NSEC_PER_SEC))) == 0;
}

static void report(const char *what, int from, OSStatus callErr, int callErrs) {
    int n = atomic_load(&gN), ok = 0, bad = 0;
    char codes[256] = "";
    for (int i = from; i < n; i++) { if (gOuts[i].status == 0 && gOuts[i].hasImage) ok++; else { bad++; char c[32]; snprintf(c, sizeof c, " %d/0x%x", (int)gOuts[i].status, gOuts[i].info); if (!strstr(codes, c) && strlen(codes) < 200) strcat(codes, c); } }
    printf("  %-62s DecodeFrame errors %d (first %d); callbacks %d: ok %d, failed %d; distinct failure status/infoFlags:%s\n", what, callErrs, (int)callErr, n - from, ok, bad, codes[0] ? codes : " (none)");
}

int main(int argc, char **argv) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IONBF, 0);
        alarm(60);
        VTPStream *s = vtp_load(argv[1]);
        CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
        Helper before[64], now[64];
        int nb = helpers(before, 64);
        VTDecompressionOutputCallbackRecord rec = {cb, NULL};
        VTDecompressionSessionRef ses = NULL;
        time_t tCreate = time(NULL);
        OSStatus st = VTDecompressionSessionCreate(NULL, fmt, NULL, NULL, &rec, &ses);
        if (st) { printf("create -> %d\n", (int)st); return 1; }
        int nn = helpers(now, 64), cands = 0;
        pid_t helper = -1;
        for (int i = 0; i < nn; i++) {
            int seen = 0;
            for (int j = 0; j < nb; j++) if (before[j].pid == now[i].pid) seen = 1;
            struct proc_bsdinfo bi; memset(&bi, 0, sizeof bi);
            proc_pidinfo(now[i].pid, PROC_PIDTBSDINFO, 0, &bi, sizeof bi);
            if (!seen && strstr(now[i].name, "VTDecoder") && now[i].uid == getuid() && llabs((long long)bi.pbi_start_tvsec - (long long)tCreate) <= 2) { cands++; helper = now[i].pid; }
        }
        printf("== %s: %s %dx%d; this pid %d; helper candidates %d (pid %d) ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(s->codec), s->width, s->height, getpid(), cands, helper);
        if (cands != 1) { printf("  helper not identified unambiguously: NOT TESTED\n"); return 0; }

        int from = 0; OSStatus ce = 0; int ces = 0;
        #define FEED(a, b, flags) do { from = atomic_load(&gN); ce = 0; ces = 0; for (uint32_t i = (a); i < (b); i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, (flags), (void *)(intptr_t)i, NULL); if (ds) { ces++; if (!ce) ce = ds; } CFRelease(sb); } } while (0)
        FEED(0, 20, 0); report("20 samples before the kill:", from, ce, ces);
        // kill while 30 more are in flight
        FEED(20, 50, kVTDecodeFrame_EnableAsynchronousDecompression);
        int killed = kill(helper, SIGKILL);
        double t0 = vtp_now();
        printf("  kill(%d, SIGKILL) -> %d\n", helper, killed);
        __block OSStatus ws = -1; __block int f2 = 0, c2s = 0; __block OSStatus c2 = 0;
        int fromAsync = from; OSStatus ceA = ce; int cesA = ces;
        int waited = within(5, ^{ ws = VTDecompressionSessionWaitForAsynchronousFrames(ses); });
        printf("  VTDecompressionSessionWaitForAsynchronousFrames: %s\n", waited ? [[NSString stringWithFormat:@"returned %d after %.1f ms", (int)ws, (vtp_now() - t0) * 1e3] UTF8String] : "STILL BLOCKED after 5 s (abandoned on its thread)");
        report("30 samples submitted async just before the kill:", fromAsync, ceA, cesA);
        uint32_t key2 = 0;
        for (uint32_t i = 1; i < s->nsamples; i++) if (s->samples[i].flags & 1) { key2 = i; break; }
        f2 = atomic_load(&gN);
        int dec = within(5, ^{ for (uint32_t i = 50; i < 55; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, (void *)(intptr_t)i, NULL); if (ds) { c2s++; if (!c2) c2 = ds; } CFRelease(sb); } });
        if (dec) report("5 more samples on the same session (sync):", f2, c2, c2s); else printf("  5 more samples on the same session (sync): DecodeFrame STILL BLOCKED after 5 s\n");
        if (dec) {
            f2 = atomic_load(&gN); c2 = 0; c2s = 0;
            int dk = within(5, ^{ for (uint32_t i = key2; i < key2 + 5; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, (void *)(intptr_t)i, NULL); if (ds) { c2s++; if (!c2) c2 = ds; } CFRelease(sb); } });
            if (dk) report("next key frame + 4 on the same session:", f2, c2, c2s); else printf("  next key frame + 4 on the same session: STILL BLOCKED after 5 s\n");
        }
        __block OSStatus ps = -1;
        int pr = within(5, ^{ CFTypeRef hw = NULL; ps = VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw); });
        printf("  VTSessionCopyProperty(UsingHardwareAcceleratedVideoDecoder) on the dead session: %s\n", pr ? [[NSString stringWithFormat:@"-> %d", (int)ps] UTF8String] : "STILL BLOCKED after 5 s");
        if (gKeep) { CVReturn lr = CVPixelBufferLockBaseAddress(gKeep, kCVPixelBufferLock_ReadOnly); const uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(gKeep, 0); printf("  a frame retained from before the kill: lock -> %d, first luma byte %d\n", lr, y ? y[0] : -1); CVPixelBufferUnlockBaseAddress(gKeep, kCVPixelBufferLock_ReadOnly); }
        double i0 = vtp_now();
        int inv = within(5, ^{ VTDecompressionSessionInvalidate(ses); });
        printf("  VTDecompressionSessionInvalidate on the dead session: %s\n", inv ? [[NSString stringWithFormat:@"returned after %.1f ms", (vtp_now() - i0) * 1e3] UTF8String] : "STILL BLOCKED after 5 s");
        // recovery: a new session
        double c0 = vtp_now();
        __block VTDecompressionSessionRef ses2 = NULL; __block OSStatus st2 = -1;
        const VTDecompressionOutputCallbackRecord *recp = &rec;
        int cr = within(5, ^{ st2 = VTDecompressionSessionCreate(NULL, fmt, NULL, NULL, recp, &ses2); });
        printf("  new VTDecompressionSessionCreate after the kill: %s\n", cr ? [[NSString stringWithFormat:@"-> %d in %.1f ms", (int)st2, (vtp_now() - c0) * 1e3] UTF8String] : "STILL BLOCKED after 5 s");
        if (cr && !st2) {
            f2 = atomic_load(&gN); c2 = 0; c2s = 0;
            int dn = within(5, ^{ for (uint32_t i = key2; i < key2 + 8; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); OSStatus ds = VTDecompressionSessionDecodeFrame(ses2, sb, 0, (void *)(intptr_t)i, NULL); if (ds) { c2s++; if (!c2) c2 = ds; } CFRelease(sb); } });
            if (dn) report("key frame + 7 on the NEW session:", f2, c2, c2s); else printf("  key frame + 7 on the NEW session: STILL BLOCKED after 5 s\n");
        }
        int na = helpers(now, 64), alive = 0; pid_t fresh = -1;
        for (int i = 0; i < na; i++) { if (now[i].pid == helper) alive = 1; int seen = 0; for (int j = 0; j < nb; j++) if (before[j].pid == now[i].pid) seen = 1; if (!seen && now[i].pid != helper && strstr(now[i].name, "VTDecoder")) fresh = now[i].pid; }
        printf("  killed helper still listed: %d; a new VTDecoderXPCService appeared: pid %d\n", alive, fresh);
        _exit(0); // abandoned watchdog threads may still be blocked inside VideoToolbox
    }
    return 0;
}
