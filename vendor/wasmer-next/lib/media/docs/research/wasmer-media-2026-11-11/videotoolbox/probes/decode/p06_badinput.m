// p06_badinput.m - exact OSStatus for malformed input, at the call and in the callback, and whether the session survives.
// usage: p06_badinput <stream.vts> [sw]     (stream must have a second key frame; "sw" forbids the hardware decoder)
#import "vtp.h"
#import <stdatomic.h>

typedef struct { int idx; OSStatus status; uint32_t info; int hasImage; } Out;
static Out gOuts[1024];
static atomic_int gN;
static int gSW;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    int n = atomic_fetch_add(&gN, 1);
    gOuts[n & 1023] = (Out){(int)(intptr_t)frame, status, info, img != NULL};
}

static VTDecompressionSessionRef mk(CMVideoFormatDescriptionRef fmt) {
    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
    VTDecompressionSessionRef ses = NULL;
    NSDictionary *spec = gSW ? @{(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: @NO} : nil;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses);
    if (st) { printf("create -> %d\n", (int)st); exit(1); }
    return ses;
}

static VTPStream *S;
static CMVideoFormatDescriptionRef F;
static uint32_t gKey2; // index of the second key frame

// Feed one sample (possibly doctored); report call status and the callback for it.
static void feed(VTDecompressionSessionRef ses, const uint8_t *data, size_t size, uint32_t like, VTDecodeFrameFlags flags, const char *what) {
    int from = atomic_load(&gN);
    CMSampleBufferRef sb = vtp_sample_raw(data, size, F, S->samples[like].pts, S->samples[like].dts, S->samples[like].dur, S->timescale);
    VTDecodeInfoFlags info = 0;
    OSStatus st = sb ? VTDecompressionSessionDecodeFrame(ses, sb, flags, (void *)(intptr_t)like, &info) : -1;
    VTDecompressionSessionWaitForAsynchronousFrames(ses);
    int n = atomic_load(&gN);
    printf("      %-58s call -> %6d (infoOut 0x%x); callbacks %d", what, (int)st, info, n - from);
    for (int i = from; i < n; i++) printf(" [status %d, info 0x%x%s%s, image %s]", (int)gOuts[i].status, gOuts[i].info, gOuts[i].info & kVTDecodeInfo_FrameDropped ? " FrameDropped" : "", gOuts[i].info & kVTDecodeInfo_SkippedLeadingFrameDropped ? " SkippedLeading" : "", gOuts[i].hasImage ? "yes" : "no");
    printf("\n");
    if (sb) CFRelease(sb);
}

static void feed_range(VTDecompressionSessionRef ses, uint32_t a, uint32_t b, VTDecodeFrameFlags flags, const char *what) {
    int from = atomic_load(&gN);
    OSStatus callErr = 0;
    for (uint32_t i = a; i < b; i++) {
        CMSampleBufferRef sb = vtp_sample(S, i, F);
        OSStatus st = VTDecompressionSessionDecodeFrame(ses, sb, flags, (void *)(intptr_t)i, NULL);
        if (st && !callErr) callErr = st;
        CFRelease(sb);
    }
    VTDecompressionSessionWaitForAsynchronousFrames(ses);
    int n = atomic_load(&gN), ok = 0, bad = 0, dropped = 0;
    char detail[600] = "";
    for (int i = from; i < n; i++) {
        if (gOuts[i].status == 0 && gOuts[i].hasImage) ok++; else { bad++; if (strlen(detail) < 500) snprintf(detail + strlen(detail), 90, " [#%d pts %lld: status %d info 0x%x image %s]", gOuts[i].idx, S->samples[gOuts[i].idx].pts / 1000, (int)gOuts[i].status, gOuts[i].info, gOuts[i].hasImage ? "yes" : "no"); }
        if (gOuts[i].info & kVTDecodeInfo_FrameDropped) dropped++;
    }
    printf("      %-58s first call error %d; callbacks %d: ok %d, not ok %d, FrameDropped flag %d%s\n", what, (int)callErr, n - from, ok, bad, dropped, detail);
}

static void survive(VTDecompressionSessionRef ses) { feed_range(ses, gKey2, gKey2 + 8 < S->nsamples ? gKey2 + 8 : S->nsamples, 0, "  survives? next key frame + 7 clean samples:"); }

int main(int argc, char **argv) {
    @autoreleasepool {
        S = vtp_load(argv[1]);
        gSW = argc > 2 && !strcmp(argv[2], "sw");
        F = vtp_fmt_atoms(S, nil);
        for (uint32_t i = 1; i < S->nsamples; i++) if (S->samples[i].flags & 1) { gKey2 = i; break; }
        printf("== %s: %s %dx%d, decoder %s; second key frame at sample %u ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(S->codec), S->width, S->height, gSW ? "SOFTWARE (hardware forbidden)" : "default (hardware)", gKey2);
        VTPSample *k = &S->samples[0], *p1 = &S->samples[1];
        for (int async = 0; async < 2; async++) {
            VTDecodeFrameFlags fl = async ? kVTDecodeFrame_EnableAsynchronousDecompression : 0;
            printf("  -- %s --\n", async ? "asynchronous (flags = EnableAsynchronousDecompression)" : "synchronous (flags = 0)");
            VTDecompressionSessionRef ses;

            printf("    truncated key frame (first half of the bytes; NAL length prefix now overruns the sample)\n");
            ses = mk(F); feed(ses, k->data, k->size / 2, 0, fl, "key frame cut to 50%:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);

            printf("    truncated key frame with the NAL length prefix rewritten to match (well-formed container, short slice data)\n");
            { NSMutableData *d = [NSMutableData dataWithBytes:k->data length:k->size / 2]; uint8_t *b = d.mutableBytes; uint32_t l = (uint32_t)d.length - 4; b[0] = l >> 24; b[1] = l >> 16; b[2] = l >> 8; b[3] = l;
              ses = mk(F); feed(ses, d.bytes, d.length, 0, fl, "key frame, slice data cut to 50%:"); feed_range(ses, 1, 5, fl, "  the 4 samples that follow it:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses); }

            printf("    truncated non-key frame after a good key frame\n");
            { NSMutableData *d = [NSMutableData dataWithBytes:p1->data length:p1->size / 2]; uint8_t *b = d.mutableBytes; uint32_t l = (uint32_t)d.length - 4; b[0] = l >> 24; b[1] = l >> 16; b[2] = l >> 8; b[3] = l;
              ses = mk(F); feed_range(ses, 0, 1, fl, "key frame (clean):"); feed(ses, d.bytes, d.length, 1, fl, "P frame, slice data cut to 50%:"); feed_range(ses, 2, 6, fl, "  the 4 samples that follow it:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses); }

            printf("    garbage\n");
            { NSMutableData *d = [NSMutableData dataWithLength:4096]; uint8_t *b = d.mutableBytes; uint32_t x = 0xC0FFEE; for (int i = 0; i < 4096; i++) { x = x * 1664525u + 1013904223u; b[i] = x >> 24; }
              ses = mk(F); feed(ses, b, 4096, 0, fl, "4096 random bytes as the first sample:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);
              b[0] = 0; b[1] = 0; b[2] = 0x0F; b[3] = 0xFC; b[4] = S->codec == 'avc1' ? 0x65 : 0x26; b[5] = S->codec == 'avc1' ? b[5] : 0x01;
              ses = mk(F); feed(ses, b, 4096, 0, fl, "random payload behind a valid length + IDR NAL header:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);
              ses = mk(F); feed_range(ses, 0, 3, fl, "3 clean samples:"); feed(ses, b, 4096, 3, fl, "then the same garbage IDR mid-stream:"); feed_range(ses, 3, 7, fl, "  the 4 clean samples that follow:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);
              uint8_t one = 0;
              ses = mk(F); feed(ses, &one, 1, 0, fl, "a 1-byte sample:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses); }

            printf("    Annex B framing (start codes instead of length prefixes)\n");
            { NSMutableData *d = [NSMutableData dataWithBytes:k->data length:k->size]; uint8_t *b = d.mutableBytes; size_t o = 0;
              while (o + 4 <= d.length) { uint32_t l = (b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3]; b[o] = 0; b[o + 1] = 0; b[o + 2] = 0; b[o + 3] = 1; o += 4 + l; }
              ses = mk(F); feed(ses, d.bytes, d.length, 0, fl, "key frame with 00 00 00 01 start codes:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses); }

            printf("    a non-key frame first (no key frame has been decoded)\n");
            ses = mk(F); feed_range(ses, 1, 5, fl, "samples 1..4 (P, B, b, b) into a fresh session:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);

            printf("    a frame whose reference was skipped (key frame 0, skip sample 1 = the P frame, then the B frames)\n");
            ses = mk(F); feed_range(ses, 0, 1, fl, "key frame (clean):"); feed_range(ses, 2, 9, fl, "samples 2..8 with sample 1 never sent:"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);

            printf("    a whole GOP's leading frames after a seek: second key frame, then samples that precede it in decode order\n");
            ses = mk(F); feed_range(ses, gKey2, gKey2 + 1, fl, "second key frame (clean):"); feed_range(ses, 2, 5, fl, "then samples 2..4 of the FIRST GOP (wrong references):"); survive(ses); VTDecompressionSessionInvalidate(ses); CFRelease(ses);
        }
    }
    return 0;
}
