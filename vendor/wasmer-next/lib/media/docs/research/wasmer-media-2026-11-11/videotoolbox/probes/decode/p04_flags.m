// p04_flags.m - DoNotOutputFrame (decode-only pre-roll), 1xRealTimePlayback, key frame + immediate drain,
// and what Invalidate does to frames still in flight (the WebCodecs reset()/close() case).
// usage: p04_flags <stream.vts>
#import "vtp.h"
#import <stdatomic.h>

typedef struct { int idx; int64_t pts; OSStatus status; uint32_t info; int hasImage; uint64_t hash; double t; } Out;
static Out gOuts[4096];
static atomic_int gN;
static int gHash;

static uint64_t luma_hash(CVImageBufferRef img) {
    CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    const uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(img, 0);
    size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(img, 0), w = CVPixelBufferGetWidth(img), h = CVPixelBufferGetHeight(img);
    uint64_t s = 1469598103934665603ull;
    for (size_t r = 0; r < h; r += 4) for (size_t c = 0; c < w; c += 4) s = (s ^ y[r * bpr + c]) * 1099511628211ull;
    CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    return s;
}

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    int n = atomic_fetch_add(&gN, 1);
    Out *o = &gOuts[n & 4095];
    o->idx = (int)(intptr_t)frame; o->pts = CMTIME_IS_VALID(pts) ? pts.value : -1; o->status = status; o->info = info; o->hasImage = img != NULL; o->t = vtp_now();
    o->hash = (img && gHash) ? luma_hash(img) : 0;
}

static VTDecompressionSessionRef mk(CMVideoFormatDescriptionRef fmt) {
    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
    VTDecompressionSessionRef ses = NULL;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, NULL, NULL, &rec, &ses);
    if (st) { printf("create -> %d\n", (int)st); exit(1); }
    return ses;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        VTPStream *s = vtp_load(argv[1]);
        CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
        uint32_t N = s->nsamples < 48 ? s->nsamples : 48, K = 20;
        printf("== %s: %s %dx%d ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(s->codec), s->width, s->height);

        // (a) reference decode, then the same with DoNotOutputFrame on the first K samples
        uint64_t ref[4096] = {0};
        gHash = 1;
        for (int mode = 0; mode < 3; mode++) { // 0 reference, 1 DoNotOutputFrame sync, 2 DoNotOutputFrame async
            atomic_store(&gN, 0);
            VTDecompressionSessionRef ses = mk(fmt);
            VTDecodeFrameFlags base = mode == 2 ? kVTDecodeFrame_EnableAsynchronousDecompression : 0;
            double tSkip = 0, tShow = 0;
            OSStatus callErr = 0;
            for (uint32_t i = 0; i < N; i++) {
                CMSampleBufferRef sb = vtp_sample(s, i, fmt);
                VTDecodeFrameFlags f = base | ((mode && i < K) ? kVTDecodeFrame_DoNotOutputFrame : 0);
                double t0 = vtp_now();
                OSStatus st = VTDecompressionSessionDecodeFrame(ses, sb, f, (void *)(intptr_t)i, NULL);
                if (mode == 1) { if (i < K) tSkip += vtp_now() - t0; else tShow += vtp_now() - t0; }
                if (st && !callErr) callErr = st;
                CFRelease(sb);
            }
            VTDecompressionSessionWaitForAsynchronousFrames(ses);
            int n = atomic_load(&gN), cbSkipped = 0, skippedWithImage = 0, skippedErr = 0, shownOK = 0, match = 0;
            uint32_t skInfo = 0;
            int64_t skPts = -2;
            for (int i = 0; i < n; i++) {
                Out *o = &gOuts[i];
                if (mode == 0) { ref[o->idx] = o->hash; continue; }
                if (o->idx < (int)K) { cbSkipped++; skippedWithImage += o->hasImage; skippedErr += o->status != 0; skInfo |= o->info; skPts = o->pts; }
                else { shownOK += (o->status == 0 && o->hasImage); match += o->hash == ref[o->idx]; }
            }
            if (mode == 0) printf("  reference decode: %d callbacks for %u samples\n", n, N);
            else printf("  DoNotOutputFrame on samples 0..%u (%s): call error %d; callbacks for flagged samples: %d (with image: %d, with error status: %d, infoFlags OR = 0x%x, pts of last = %lld); later samples ok: %d/%u, bit-identical luma to reference: %d/%u%s\n",
                        K - 1, mode == 1 ? "sync" : "async", (int)callErr, cbSkipped, skippedWithImage, skippedErr, skInfo, skPts, shownOK, N - K, match, N - K,
                        mode == 1 ? [[NSString stringWithFormat:@"; sync ms/frame: flagged %.2f, output %.2f", tSkip * 1e3 / K, tShow * 1e3 / (N - K)] UTF8String] : "");
            VTDecompressionSessionInvalidate(ses);
            CFRelease(ses);
        }
        gHash = 0;

        // (b) 1xRealTimePlayback: is throughput capped at 1x?
        for (int rt = 0; rt < 2; rt++) {
            atomic_store(&gN, 0);
            VTDecompressionSessionRef ses = mk(fmt);
            VTDecodeFrameFlags f = kVTDecodeFrame_EnableAsynchronousDecompression | (rt ? kVTDecodeFrame_1xRealTimePlayback : 0);
            double t0 = vtp_now(), c0 = vtp_cpu();
            for (uint32_t i = 0; i < s->nsamples; i++) {
                CMSampleBufferRef sb = vtp_sample(s, i, fmt);
                VTDecompressionSessionDecodeFrame(ses, sb, f, (void *)(intptr_t)i, NULL);
                CFRelease(sb);
            }
            VTDecompressionSessionWaitForAsynchronousFrames(ses);
            double dt = vtp_now() - t0;
            int errs = 0;
            for (int i = 0; i < atomic_load(&gN); i++) errs += gOuts[i].status != 0;
            printf("  %s: %u frames (%.2f s of media) in %.1f ms = %.0f fps (%.1fx real time), process CPU %.1f ms, callbacks %d, errors %d\n", rt ? "async + 1xRealTimePlayback" : "async                     ",
                   s->nsamples, (double)s->samples[1].dur * s->nsamples / s->timescale, dt * 1e3, s->nsamples / dt, s->nsamples / dt / ((double)s->timescale / s->samples[0].dur), (vtp_cpu() - c0) * 1e3, atomic_load(&gN), errs);
            VTDecompressionSessionInvalidate(ses);
            CFRelease(ses);
        }

        // (c) key frame followed immediately by drain
        for (int async = 0; async < 2; async++) {
            atomic_store(&gN, 0);
            double tc = vtp_now();
            VTDecompressionSessionRef ses = mk(fmt);
            double t0 = vtp_now();
            CMSampleBufferRef sb = vtp_sample(s, 0, fmt);
            OSStatus st = VTDecompressionSessionDecodeFrame(ses, sb, async ? kVTDecodeFrame_EnableAsynchronousDecompression | kVTDecodeFrame_EnableTemporalProcessing : 0, NULL, NULL);
            double t1 = vtp_now();
            int atReturn = atomic_load(&gN);
            OSStatus fs = VTDecompressionSessionFinishDelayedFrames(ses);
            int atFinish = atomic_load(&gN);
            OSStatus ws = VTDecompressionSessionWaitForAsynchronousFrames(ses);
            double t2 = vtp_now();
            int n = atomic_load(&gN);
            printf("  key frame + drain (%s): session create %.2f ms; DecodeFrame -> %d in %.2f ms (callbacks by then: %d); FinishDelayedFrames -> %d (callbacks: %d); WaitForAsynchronousFrames -> %d, total %.2f ms; callbacks %d, status %d, image %s, pts %lld\n",
                   async ? "async+temporal" : "sync", (t0 - tc) * 1e3, (int)st, (t1 - t0) * 1e3, atReturn, (int)fs, atFinish, (int)ws, (t2 - t0) * 1e3, n, n ? (int)gOuts[0].status : -1, n && gOuts[0].hasImage ? "yes" : "no", n ? gOuts[0].pts : -1);
            CFRelease(sb);
            // a second drain on an already-empty session, then keep decoding after the drain
            OSStatus ws2 = VTDecompressionSessionWaitForAsynchronousFrames(ses);
            int ok = 0;
            atomic_store(&gN, 0);
            for (uint32_t i = 1; i < 9; i++) { CMSampleBufferRef b = vtp_sample(s, i, fmt); VTDecompressionSessionDecodeFrame(ses, b, 0, (void *)(intptr_t)i, NULL); CFRelease(b); }
            for (int i = 0; i < atomic_load(&gN); i++) ok += gOuts[i].status == 0 && gOuts[i].hasImage;
            printf("    second drain on empty session -> %d; decoding samples 1..8 after the drain (no new key frame): %d/8 ok\n", (int)ws2, ok);
            VTDecompressionSessionInvalidate(ses);
            CFRelease(ses);
        }

        // (d) Invalidate with frames in flight (reset / close)
        for (int rep = 0; rep < 3; rep++) {
            atomic_store(&gN, 0);
            VTDecompressionSessionRef ses = mk(fmt);
            uint32_t fed = 0;
            for (uint32_t i = 0; i < 40 && i < s->nsamples; i++, fed++) {
                CMSampleBufferRef sb = vtp_sample(s, i, fmt);
                VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, (void *)(intptr_t)i, NULL);
                CFRelease(sb);
            }
            int before = atomic_load(&gN);
            double t0 = vtp_now();
            VTDecompressionSessionInvalidate(ses);
            double t1 = vtp_now();
            int atReturn = atomic_load(&gN);
            usleep(200 * 1000);
            int after = atomic_load(&gN), ok = 0, err = 0;
            OSStatus firstErr = 0;
            uint32_t info = 0;
            for (int i = 0; i < after; i++) { if (gOuts[i].status) { err++; if (!firstErr) firstErr = gOuts[i].status; info |= gOuts[i].info; } else ok++; }
            CMSampleBufferRef sb = vtp_sample(s, 0, fmt);
            OSStatus post = VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL);
            CFRelease(sb);
            printf("  Invalidate with frames in flight: fed %u async, callbacks before Invalidate %d, when Invalidate returned (%.2f ms) %d, 200 ms later %d; ok %d, error callbacks %d (first status %d, infoFlags 0x%x); so %d frames never got a callback; DecodeFrame after Invalidate -> %d\n",
                   fed, before, (t1 - t0) * 1e3, atReturn, after, ok, err, (int)firstErr, info, (int)fed - after, (int)post);
            CFRelease(ses);
        }
    }
    return 0;
}
