// p02_fmtdesc.m - can the WebCodecs "description" (avcC / hvcC bytes) be passed through unparsed?
// Builds the format description two ways and decodes with each; also tries wrong / zero dimensions.
// usage: p02_fmtdesc <stream.vts> ...
#import "vtp.h"

static int gOK, gErr;
static OSStatus gFirstErr;
static uint64_t gSum;
static int gW, gH;
static OSType gPF;
static uint8_t *gRef; // frame 0 luma of the first successful decode of this stream (path A)
static int gRefW, gRefH;
static double gMadScaled = -1, gMadCropped = -1; // mean abs luma difference vs the reference under each hypothesis

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    if (status || !img) { if (!gErr) gFirstErr = status; gErr++; return; }
    gOK++;
    if ((intptr_t)frame == 0) {
        gW = (int)CVPixelBufferGetWidth(img); gH = (int)CVPixelBufferGetHeight(img); gPF = CVPixelBufferGetPixelFormatType(img);
        CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
        const uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(img, 0);
        size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(img, 0);
        uint64_t s = 0;
        for (int r = 0; r < gH; r++) for (int c = 0; c < gW; c++) s = s * 31 + y[r * bpr + c];
        gSum = s;
        if (!gRef) {
            gRef = malloc((size_t)gW * gH); gRefW = gW; gRefH = gH;
            for (int r = 0; r < gH; r++) memcpy(gRef + (size_t)r * gW, y + r * bpr, gW);
        } else if (gW != gRefW || gH != gRefH) {
            double ds = 0, dc = 0; long n = 0, nc = 0;
            for (int r = 0; r < gH; r += 3) for (int c = 0; c < gW; c += 3) {
                int v = y[r * bpr + c];
                int sr = (int)((r + 0.5) * gRefH / gH), sc = (int)((c + 0.5) * gRefW / gW);
                ds += abs(v - gRef[(size_t)sr * gRefW + sc]); n++;
                if (r < gRefH && c < gRefW) { dc += abs(v - gRef[(size_t)r * gRefW + c]); nc++; }
            }
            gMadScaled = ds / n; gMadCropped = nc ? dc / nc : -1;
        }
        CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    }
}

static void try_fmt(VTPStream *s, CMVideoFormatDescriptionRef fmt, OSStatus fmtStatus, const char *label) {
    gOK = gErr = 0; gFirstErr = 0; gSum = 0; gW = gH = 0; gPF = 0; gMadScaled = gMadCropped = -1;
    if (!fmt) { printf("  %-46s format description: FAILED %d\n", label, (int)fmtStatus); return; }
    CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions(fmt);
    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
    VTDecompressionSessionRef ses = NULL;
    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, NULL, NULL, &rec, &ses);
    if (st) { printf("  %-46s fmt dims %dx%d; VTDecompressionSessionCreate -> %d\n", label, d.width, d.height, (int)st); return; }
    OSStatus firstCall = 0;
    uint32_t n = s->nsamples < 12 ? s->nsamples : 12;
    for (uint32_t i = 0; i < n; i++) {
        CMSampleBufferRef sb = vtp_sample(s, i, fmt);
        OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, (void *)(intptr_t)i, NULL);
        if (ds && !firstCall) firstCall = ds;
        CFRelease(sb);
    }
    VTDecompressionSessionWaitForAsynchronousFrames(ses);
    printf("  %-46s fmt dims %dx%d; create 0; %d/%u frames ok, %d callback errors (first %d), first call error %d; frame0 %dx%d %s luma-hash %016llx\n",
           label, d.width, d.height, gOK, n, gErr, (int)gFirstErr, (int)firstCall, gW, gH, vtp_4cc(gPF), gSum);
    if (gMadScaled >= 0) printf("  %-46s   output differs in size from the stream: mean |luma - reference| = %.1f if the picture was SCALED, %.1f if it was CROPPED/PADDED\n", "", gMadScaled, gMadCropped);
    VTDecompressionSessionInvalidate(ses);
    CFRelease(ses);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        for (int a = 1; a < argc; a++) {
            VTPStream *s = vtp_load(argv[a]);
            free(gRef); gRef = NULL;
            printf("\n== %s: %s %dx%d, config record %s %lu bytes ==\n", strrchr(argv[a], '/') + 1, vtp_4cc(s->codec), s->width, s->height, vtp_atom_name(s->codec).UTF8String, (unsigned long)s->config.length);
            OSStatus st = 0;
            int nsets = 0;
            CMVideoFormatDescriptionRef A = vtp_fmt_atoms_cfg(s->codec, s->width, s->height, s->config, nil, &st);
            try_fmt(s, A, st, "A: Create + SampleDescriptionExtensionAtoms");
            CMVideoFormatDescriptionRef B = vtp_fmt_paramsets(s, &st, &nsets);
            char lb[96];
            snprintf(lb, sizeof lb, "B: CreateFrom%sParameterSets (%d sets)", s->codec == 'avc1' ? "H264" : "HEVC", nsets);
            try_fmt(s, B, st, lb);
            if (A && B) {
                printf("  CMFormatDescriptionEqual(A, B) = %d\n", CMFormatDescriptionEqual(A, B));
                printf("  A extensions: %s\n", vtp_cfstr(CMFormatDescriptionGetExtensions(A)));
                printf("  B extensions: %s\n", vtp_cfstr(CMFormatDescriptionGetExtensions(B)));
            }
            CMVideoFormatDescriptionRef Z = vtp_fmt_atoms_cfg(s->codec, 0, 0, s->config, nil, &st);
            try_fmt(s, Z, st, "A with width=0 height=0");
            CMVideoFormatDescriptionRef W = vtp_fmt_atoms_cfg(s->codec, 320, 240, s->config, nil, &st);
            try_fmt(s, W, st, "A with wrong dims 320x240");
            CMVideoFormatDescriptionRef G = vtp_fmt_atoms_cfg(s->codec, 7680, 4320, s->config, nil, &st);
            try_fmt(s, G, st, "A with wrong dims 7680x4320");
            CMVideoFormatDescriptionRef N = vtp_fmt_atoms_cfg(s->codec, s->width, s->height, nil, nil, &st);
            try_fmt(s, N, st, "no config record at all");
            NSData *trunc = [s->config subdataWithRange:NSMakeRange(0, s->config.length / 2)];
            CMVideoFormatDescriptionRef T = vtp_fmt_atoms_cfg(s->codec, s->width, s->height, trunc, nil, &st);
            try_fmt(s, T, st, "config record truncated to half");
            NSMutableData *junk = [NSMutableData dataWithLength:s->config.length];
            memset(junk.mutableBytes, 0xA5, junk.length);
            CMVideoFormatDescriptionRef J = vtp_fmt_atoms_cfg(s->codec, s->width, s->height, junk, nil, &st);
            try_fmt(s, J, st, "config record = 0xA5 bytes");
        }
    }
    return 0;
}
