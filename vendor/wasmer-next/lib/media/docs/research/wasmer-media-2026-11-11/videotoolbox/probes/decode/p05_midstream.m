// p05_midstream.m - mid-stream format changes.
//  1. VTDecompressionSessionCanAcceptFormatDescription for a set of candidate descriptions
//  2. what happens if the new stream is fed to the old session anyway (with the new description on the sample,
//     and with the OLD description on the sample but the new parameter sets in-band)
//  3. cost of tearing a session down and creating a new one
// usage: p05_midstream <base.vts> <other.vts> ...
#import "vtp.h"
#import <stdatomic.h>

typedef struct { int idx; OSStatus status; uint32_t info; int w, h; OSType pf; } Out;
static Out gOuts[1024];
static atomic_int gN;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    int n = atomic_fetch_add(&gN, 1);
    Out *o = &gOuts[n & 1023];
    o->idx = (int)(intptr_t)frame; o->status = status; o->info = info;
    o->w = img ? (int)CVPixelBufferGetWidth(img) : 0; o->h = img ? (int)CVPixelBufferGetHeight(img) : 0; o->pf = img ? CVPixelBufferGetPixelFormatType(img) : 0;
}

static VTDecompressionSessionRef mk(CMVideoFormatDescriptionRef fmt, OSStatus *st) {
    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
    VTDecompressionSessionRef ses = NULL;
    *st = VTDecompressionSessionCreate(NULL, fmt, NULL, NULL, &rec, &ses);
    return ses;
}

static void summarize(const char *label, int from, OSStatus callErr) {
    int n = atomic_load(&gN), ok = 0, err = 0;
    OSStatus first = 0;
    Out *lastOK = NULL;
    for (int i = from; i < n; i++) { if (gOuts[i].status == 0 && gOuts[i].w) { ok++; lastOK = &gOuts[i]; } else { err++; if (!first) first = gOuts[i].status; } }
    printf("      %s: first DecodeFrame error %d; callbacks %d: ok %d, failed %d (first status %d)", label, (int)callErr, n - from, ok, err, (int)first);
    if (lastOK) printf("; output %dx%d '%s'", lastOK->w, lastOK->h, vtp_4cc(lastOK->pf));
    printf("\n");
}

// parameter sets of a stream as length-prefixed NAL units (to prepend in-band)
static NSData *inband_paramsets(VTPStream *s) {
    NSMutableData *d = [NSMutableData data];
    const uint8_t *c = s->config.bytes;
    size_t n = s->config.length, o;
    #define PUT(len) do { uint8_t l4[4] = {0, 0, (uint8_t)((len) >> 8), (uint8_t)(len)}; [d appendBytes:l4 length:4]; [d appendBytes:c + o length:(len)]; o += (len); } while (0)
    if (s->codec == 'avc1') {
        o = 5;
        int nsps = c[o++] & 31;
        for (int i = 0; i < nsps; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; PUT(l); }
        int npps = c[o++];
        for (int i = 0; i < npps; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; PUT(l); }
    } else {
        int narr = c[22];
        o = 23;
        for (int a = 0; a < narr && o + 3 <= n; a++) { o++; int cnt = (c[o] << 8) | c[o + 1]; o += 2; for (int i = 0; i < cnt; i++) { size_t l = (c[o] << 8) | c[o + 1]; o += 2; PUT(l); } }
    }
    return d;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        VTPStream *A = vtp_load(argv[1]);
        CMVideoFormatDescriptionRef fa = vtp_fmt_atoms(A, nil);
        OSStatus st;
        printf("== base session: %s (%s %dx%d) ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(A->codec), A->width, A->height);
        VTDecompressionSessionRef ses = mk(fa, &st);
        for (uint32_t i = 0; i < 8; i++) { CMSampleBufferRef sb = vtp_sample(A, i, fa); VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL); CFRelease(sb); }

        printf("  1. VTDecompressionSessionCanAcceptFormatDescription (session has decoded 8 frames):\n");
        CMVideoFormatDescriptionRef same2 = vtp_fmt_atoms(A, nil), ps = vtp_fmt_paramsets(A, &st, NULL);
        CMVideoFormatDescriptionRef col = vtp_fmt_atoms(A, @{(__bridge NSString *)kCMFormatDescriptionExtension_ColorPrimaries: (__bridge NSString *)kCMFormatDescriptionColorPrimaries_ITU_R_2020});
        CMVideoFormatDescriptionRef dims = vtp_fmt_atoms_cfg(A->codec, A->width / 2, A->height / 2, A->config, nil, &st);
        printf("      the same object                                   -> %d\n", VTDecompressionSessionCanAcceptFormatDescription(ses, fa));
        printf("      a second description built from the same bytes    -> %d\n", VTDecompressionSessionCanAcceptFormatDescription(ses, same2));
        printf("      same stream, built from parameter sets            -> %d\n", VTDecompressionSessionCanAcceptFormatDescription(ses, ps));
        printf("      same bytes + a ColorPrimaries extension           -> %d\n", VTDecompressionSessionCanAcceptFormatDescription(ses, col));
        printf("      same config record, half the declared dimensions  -> %d\n", VTDecompressionSessionCanAcceptFormatDescription(ses, dims));
        for (int a = 2; a < argc; a++) {
            VTPStream *B = vtp_load(argv[a]);
            CMVideoFormatDescriptionRef fb = vtp_fmt_atoms(B, nil);
            printf("      %-28s (%s %dx%d, config %lu bytes%s) -> %d\n", strrchr(argv[a], '/') + 1, vtp_4cc(B->codec), B->width, B->height, (unsigned long)B->config.length,
                   [B->config isEqualToData:A->config] ? ", identical config record" : "", VTDecompressionSessionCanAcceptFormatDescription(ses, fb));
            CFRelease(fb);
        }
        VTDecompressionSessionInvalidate(ses);
        CFRelease(ses);

        printf("  2. feeding the other stream to the old session anyway (fresh session per case, 8 base frames first):\n");
        for (int a = 2; a < argc; a++) {
            VTPStream *B = vtp_load(argv[a]);
            CMVideoFormatDescriptionRef fb = vtp_fmt_atoms(B, nil);
            printf("    -> %s (%s %dx%d)\n", strrchr(argv[a], '/') + 1, vtp_4cc(B->codec), B->width, B->height);
            for (int mode = 0; mode < 3; mode++) {
                if (mode == 2 && B->codec != A->codec) continue;
                atomic_store(&gN, 0);
                ses = mk(fa, &st);
                for (uint32_t i = 0; i < 8; i++) { CMSampleBufferRef sb = vtp_sample(A, i, fa); VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL); CFRelease(sb); }
                int from = atomic_load(&gN);
                OSStatus callErr = 0;
                NSData *psets = inband_paramsets(B);
                uint32_t nb = B->nsamples < 8 ? B->nsamples : 8;
                for (uint32_t i = 0; i < nb; i++) {
                    CMSampleBufferRef sb;
                    NSMutableData *joined = nil;
                    if (mode == 0) sb = vtp_sample(B, i, fb);                       // new description on the sample
                    else if (mode == 1) sb = vtp_sample(B, i, fa);                  // old description, new bitstream
                    else {                                                           // old description, new parameter sets in-band on the key frame
                        joined = [NSMutableData dataWithData:(i == 0 ? psets : [NSData data])];
                        [joined appendBytes:B->samples[i].data length:B->samples[i].size];
                        sb = vtp_sample_raw(joined.bytes, joined.length, fa, B->samples[i].pts, B->samples[i].dts, B->samples[i].dur, B->timescale);
                    }
                    OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, (void *)(intptr_t)i, NULL);
                    if (ds && !callErr) callErr = ds;
                    CFRelease(sb);
                    joined = nil;
                }
                VTDecompressionSessionWaitForAsynchronousFrames(ses);
                summarize(mode == 0 ? "samples carry the NEW format description          " : mode == 1 ? "samples carry the OLD format description          " : "OLD description + new parameter sets in-band (IDR)", from, callErr);
                // does the session still decode the base stream afterwards (from its key frame)?
                from = atomic_load(&gN);
                callErr = 0;
                for (uint32_t i = 0; i < 8; i++) { CMSampleBufferRef sb = vtp_sample(A, i, fa); OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL); if (ds && !callErr) callErr = ds; CFRelease(sb); }
                summarize("  ... then the base stream again from its key frame", from, callErr);
                VTDecompressionSessionInvalidate(ses);
                CFRelease(ses);
            }
            CFRelease(fb);
        }

        printf("  3. cost of replacing a session (median of 21):\n");
        for (int a = 1; a < argc; a++) {
            VTPStream *B = vtp_load(argv[a]);
            CMVideoFormatDescriptionRef fb = vtp_fmt_atoms(B, nil);
            double tInv[21], tCreate[21], tFirst[21], tFmt[21];
            for (int r = 0; r < 21; r++) {
                double t0 = vtp_now();
                CMVideoFormatDescriptionRef f2 = vtp_fmt_atoms(B, nil);
                double t1 = vtp_now();
                ses = mk(f2, &st);
                double t2 = vtp_now();
                CMSampleBufferRef sb = vtp_sample(B, 0, f2);
                VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL);
                double t3 = vtp_now();
                CFRelease(sb);
                for (uint32_t i = 1; i < 6 && i < B->nsamples; i++) { sb = vtp_sample(B, i, f2); VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL); CFRelease(sb); }
                double t4 = vtp_now();
                VTDecompressionSessionInvalidate(ses);
                CFRelease(ses);
                double t5 = vtp_now();
                CFRelease(f2);
                tFmt[r] = t1 - t0; tCreate[r] = t2 - t1; tFirst[r] = t3 - t2; tInv[r] = t5 - t4;
            }
            #define MED(x) ({ for (int i = 0; i < 21; i++) for (int j = i + 1; j < 21; j++) if (x[j] < x[i]) { double t = x[i]; x[i] = x[j]; x[j] = t; } x[10] * 1e3; })
            double mf = MED(tFmt), mc = MED(tCreate), m1 = MED(tFirst), mi = MED(tInv);
            printf("      %-28s format description %.3f ms, VTDecompressionSessionCreate %.2f ms (min %.2f, max %.2f), first key frame decoded (sync) %.2f ms, Invalidate+release with frames in flight %.2f ms => replace + first frame = %.2f ms\n",
                   strrchr(argv[a], '/') + 1, mf, mc, tCreate[0] * 1e3, tCreate[20] * 1e3, m1, mi, mf + mc + m1 + mi);
            CFRelease(fb);
        }
    }
    return 0;
}
