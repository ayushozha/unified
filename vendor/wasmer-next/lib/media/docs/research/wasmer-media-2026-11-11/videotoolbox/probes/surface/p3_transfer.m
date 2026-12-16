// p3_transfer: is VTPixelTransferSession the right implementation of VideoFrame.copyTo(with format conversion),
// of the GPU-less fallback, and of "wrap guest pixels as an encoder input"? And what does VTPixelRotationSession do?
//  1  format matrix at 1920x1080: status, cost, into IOSurface and into caller-owned (malloc) memory
//  2  which YCbCr matrix is applied (tagged 709, tagged 601, untagged source)
//  3  scaling modes and destination colour properties
//  4  rotation / flip
#import "vt_common.h"
#import <CoreGraphics/CoreGraphics.h>

static int gReleased;
static void rel_bytes(void *refcon, const void *base) { gReleased++; }
static void rel_planar(void *refcon, const void *dataPtr, size_t dataSize, size_t n, const void *planes[]) { gReleased++; }

typedef struct { CVPixelBufferRef pb; uint8_t *mem; size_t memSize; } Dst;

static int planes_of(OSType f) {
    switch (f) { case kCVPixelFormatType_420YpCbCr8Planar: case kCVPixelFormatType_420YpCbCr8PlanarFullRange: return 3;
                 case kCVPixelFormatType_32BGRA: case kCVPixelFormatType_32RGBA: case kCVPixelFormatType_32ARGB: case kCVPixelFormatType_24RGB: case kCVPixelFormatType_64RGBAHalf: return 0;
                 default: return 2; }
}
static int bytes_per_sample(OSType f) {
    return (f == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange || f == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange) ? 2 : 1;
}

// Destination either IOSurface-backed (CoreVideo allocates) or wrapped around malloc'd caller memory.
static Dst make_dst(OSType fmt, int w, int h, int callerMemory, CVReturn *err) {
    Dst d = { NULL, NULL, 0 };
    if (!callerMemory) {
        *err = CVPixelBufferCreate(NULL, w, h, fmt, (__bridge CFDictionaryRef)@{ (id)kCVPixelBufferIOSurfacePropertiesKey : @{} }, &d.pb);
        return d;
    }
    int np = planes_of(fmt);
    if (np == 0) {
        size_t bpp = (fmt == kCVPixelFormatType_24RGB) ? 3 : (fmt == kCVPixelFormatType_64RGBAHalf ? 8 : 4);
        d.memSize = (size_t)w * h * bpp; d.mem = calloc(1, d.memSize);
        *err = CVPixelBufferCreateWithBytes(NULL, w, h, fmt, d.mem, (size_t)w * bpp, rel_bytes, NULL, NULL, &d.pb);
    } else {
        int bs = bytes_per_sample(fmt);
        size_t ysz = (size_t)w * h * bs, csz = (np == 3) ? (size_t)(w / 2) * (h / 2) : (size_t)w * (h / 2) * bs;
        d.memSize = ysz + csz * (np == 3 ? 2 : 1); d.mem = calloc(1, d.memSize);
        void *base[3] = { d.mem, d.mem + ysz, d.mem + ysz + csz };
        size_t pw[3] = { w, w / 2, w / 2 }, ph[3] = { h, h / 2, h / 2 };
        size_t bpr[3] = { (size_t)w * bs, np == 3 ? (size_t)w / 2 : (size_t)w * bs, (size_t)w / 2 };
        *err = CVPixelBufferCreateWithPlanarBytes(NULL, w, h, fmt, NULL, 0, (size_t)np, base, pw, ph, bpr, rel_planar, NULL, NULL, &d.pb);
    }
    return d;
}
static void free_dst(Dst *d) { if (d->pb) CVPixelBufferRelease(d->pb); free(d->mem); d->pb = NULL; d->mem = NULL; }

static int nonzero(const Dst *d) {
    if (d->mem) { for (size_t i = 0; i < d->memSize; i += 97) if (d->mem[i]) return 1; return 0; }
    CVPixelBufferLockBaseAddress(d->pb, kCVPixelBufferLock_ReadOnly);
    const uint8_t *p = CVPixelBufferIsPlanar(d->pb) ? CVPixelBufferGetBaseAddressOfPlane(d->pb, 0) : CVPixelBufferGetBaseAddress(d->pb);
    size_t n = (CVPixelBufferIsPlanar(d->pb) ? CVPixelBufferGetBytesPerRowOfPlane(d->pb, 0) : CVPixelBufferGetBytesPerRow(d->pb)) * CVPixelBufferGetHeight(d->pb);
    int nz = 0; for (size_t i = 0; i < n; i += 97) if (p[i]) { nz = 1; break; }
    CVPixelBufferUnlockBaseAddress(d->pb, kCVPixelBufferLock_ReadOnly);
    return nz;
}

static void tag(CVPixelBufferRef pb, CFStringRef matrix) {
    if (!matrix) return;
    CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, matrix, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
}

static uint64_t dst_sum(const Dst *d) {
    uint64_t h = 1469598103934665603ull;
    if (d->mem) { for (size_t i = 0; i < d->memSize; i += 61) { h ^= d->mem[i]; h *= 1099511628211ull; } return h; }
    CVPixelBufferLockBaseAddress(d->pb, kCVPixelBufferLock_ReadOnly);
    const uint8_t *p = CVPixelBufferIsPlanar(d->pb) ? CVPixelBufferGetBaseAddressOfPlane(d->pb, 0) : CVPixelBufferGetBaseAddress(d->pb);
    size_t n = (CVPixelBufferIsPlanar(d->pb) ? CVPixelBufferGetBytesPerRowOfPlane(d->pb, 0) : CVPixelBufferGetBytesPerRow(d->pb)) * CVPixelBufferGetHeight(d->pb);
    for (size_t i = 0; i < n; i += 61) { h ^= p[i]; h *= 1099511628211ull; }
    CVPixelBufferUnlockBaseAddress(d->pb, kCVPixelBufferLock_ReadOnly);
    return h;
}

// Timing alternates between two different source frames so that no layer can skip a repeated transfer;
// "tracks-source" = the destination content differs after transferring a different source frame.
static void run_case(VTPixelTransferSessionRef s, const char *label, CVPixelBufferRef src, OSType dfmt, int dw, int dh, int callerMem) {
    char c1[5], c2[5]; CVReturn cerr = 0;
    Dst d = make_dst(dfmt, dw, dh, callerMem, &cerr);
    if (cerr != kCVReturnSuccess || !d.pb) {
        printf("  %-30s '%s' -> '%s' %dx%d %-9s  destination buffer create failed: %d\n", label, fcc(CVPixelBufferGetPixelFormatType(src), c1), fcc(dfmt, c2), dw, dh, callerMem ? "caller" : "IOSurface", cerr);
        free_dst(&d); return;
    }
    OSType sf = CVPixelBufferGetPixelFormatType(src);
    CVPixelBufferRef alt = NULL;
    if (CVPixelBufferGetIOSurface(src) && (sf == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange || sf == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange)) {
        alt = make_frame((int)CVPixelBufferGetWidth(src), (int)CVPixelBufferGetHeight(src), 17, sf);
        CVBufferPropagateAttachments(src, alt);
    }
    double t0 = now_ms();
    OSStatus st = VTPixelTransferSessionTransferImage(s, src, d.pb);
    double first = now_ms() - t0;
    double avg = 0; int n = 40; uint64_t sumA = 0, sumB = 0;
    if (st == noErr) {
        sumA = dst_sum(&d);
        t0 = now_ms();
        for (int i = 0; i < n; i++) VTPixelTransferSessionTransferImage(s, (alt && (i & 1) == 0) ? alt : src, d.pb);
        avg = (now_ms() - t0) / n;
        if (alt) { VTPixelTransferSessionTransferImage(s, alt, d.pb); sumB = dst_sum(&d); }
    }
    printf("  %-30s '%s' -> '%s' %4dx%-4d %-9s status=%-6d first=%6.2f ms  steady=%5.2f ms  wrote-pixels=%s tracks-source=%s\n", label,
           fcc(sf, c1), fcc(dfmt, c2), dw, dh, callerMem ? "caller" : "IOSurface", (int)st, first, avg,
           st == noErr ? (nonzero(&d) ? "yes" : "NO") : "-", !alt ? "n/a" : (sumA != sumB ? "yes" : "NO"));
    if (alt) CVPixelBufferRelease(alt);
    free_dst(&d);
}

static void matrix_case(VTPixelTransferSessionRef s, const char *label, int w, int h, CFStringRef srcMatrix) {
    CVPixelBufferRef src = make_frame(w, h, 3, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    tag(src, srcMatrix);
    int px = w - 120, py = h - 80;
    CVPixelBufferLockBaseAddress(src, kCVPixelBufferLock_ReadOnly);
    const uint8_t *yp = CVPixelBufferGetBaseAddressOfPlane(src, 0), *uvp = CVPixelBufferGetBaseAddressOfPlane(src, 1);
    // average a 2x2 luma block to match the chroma sample
    size_t ys = CVPixelBufferGetBytesPerRowOfPlane(src, 0), us = CVPixelBufferGetBytesPerRowOfPlane(src, 1);
    double Y = (yp[py * ys + px] + yp[py * ys + px + 1] + yp[(py + 1) * ys + px] + yp[(py + 1) * ys + px + 1]) / 4.0;
    double U = uvp[(py / 2) * us + (px / 2) * 2], V = uvp[(py / 2) * us + (px / 2) * 2 + 1];
    CVPixelBufferUnlockBaseAddress(src, kCVPixelBufferLock_ReadOnly);
    CVReturn cerr; Dst d = make_dst(kCVPixelFormatType_32BGRA, w, h, 1, &cerr);
    OSStatus st = VTPixelTransferSessionTransferImage(s, src, d.pb);
    const uint8_t *q = d.mem + ((size_t)py * w + px) * 4;
    double yc = 1.1644 * (Y - 16), cb = U - 128, cr = V - 128;
    char b[160];
    CFTypeRef dm = CVBufferCopyAttachment(d.pb, kCVImageBufferYCbCrMatrixKey, NULL);
    CFTypeRef dp = CVBufferCopyAttachment(d.pb, kCVImageBufferColorPrimariesKey, NULL);
    printf("  %-22s %dx%d status=%d  src YUV=(%.0f,%.0f,%.0f)  got RGB=(%d,%d,%d)  BT.709 predicts (%.0f,%.0f,%.0f)  BT.601 predicts (%.0f,%.0f,%.0f)  dst matrix tag=%s",
           label, w, h, (int)st, Y, U, V, q[2], q[1], q[0],
           yc + 1.7927 * cr, yc - 0.2132 * cb - 0.5329 * cr, yc + 2.1124 * cb,
           yc + 1.5960 * cr, yc - 0.3918 * cb - 0.8130 * cr, yc + 2.0172 * cb, dm ? cfstr(dm, b, sizeof b) : "(none)");
    printf(" primaries tag=%s\n", dp ? cfstr(dp, b, sizeof b) : "(none)");
    if (dm) CFRelease(dm);
    if (dp) CFRelease(dp);
    free_dst(&d); CVPixelBufferRelease(src);
}

int main(void) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IOLBF, 0);
        printf("p3_transfer: macOS %s\n", [[[NSProcessInfo processInfo] operatingSystemVersionString] UTF8String]);
        VTPixelTransferSessionRef s = NULL;
        OSStatus st = VTPixelTransferSessionCreate(NULL, &s);
        printf("VTPixelTransferSessionCreate -> %d\n", (int)st);
        const int W = 1920, H = 1080;

        CVPixelBufferRef nv12 = make_frame(W, H, 3, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange); tag(nv12, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        CVPixelBufferRef p010 = make_frame(W, H, 3, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange); tag(p010, kCVImageBufferYCbCrMatrix_ITU_R_709_2);

        printf("\n[1] format matrix (source is an IOSurface-backed frame as a decoder would return it)\n");
        struct { OSType f; const char *n; } dst[] = {
            { kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, "NV12 video" }, { kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, "NV12 full" },
            { kCVPixelFormatType_420YpCbCr8Planar, "I420" }, { kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange, "P010" },
            { kCVPixelFormatType_32BGRA, "BGRA" }, { kCVPixelFormatType_32RGBA, "RGBA" }, { kCVPixelFormatType_32ARGB, "ARGB" },
            { kCVPixelFormatType_24RGB, "RGB24" }, { kCVPixelFormatType_64RGBAHalf, "RGBA f16" },
        };
        for (int cm = 0; cm < 2; cm++)
            for (size_t i = 0; i < sizeof dst / sizeof dst[0]; i++) run_case(s, dst[i].n, nv12, dst[i].f, W, H, cm);
        printf("  -- 10-bit source\n");
        run_case(s, "P010 -> BGRA", p010, kCVPixelFormatType_32BGRA, W, H, 1);
        run_case(s, "P010 -> I420 (8-bit)", p010, kCVPixelFormatType_420YpCbCr8Planar, W, H, 1);
        run_case(s, "P010 -> NV12", p010, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, W, H, 0);
        run_case(s, "P010 -> RGBA f16", p010, kCVPixelFormatType_64RGBAHalf, W, H, 0);
        printf("  -- scaling\n");
        run_case(s, "NV12 1080p -> 720p", nv12, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 1280, 720, 0);
        run_case(s, "NV12 1080p -> 360p BGRA", nv12, kCVPixelFormatType_32BGRA, 640, 360, 1);
        run_case(s, "NV12 1080p -> 2160p", nv12, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 3840, 2160, 0);
        printf("  -- caller-owned SOURCE (new VideoFrame(buffer) -> encoder-ready IOSurface)\n");
        {
            CVReturn cerr;
            Dst i420 = make_dst(kCVPixelFormatType_420YpCbCr8Planar, W, H, 1, &cerr);
            st = VTPixelTransferSessionTransferImage(s, nv12, i420.pb);   // fill it with real content
            run_case(s, "I420 caller -> NV12", i420.pb, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, W, H, 0);
            Dst bgra = make_dst(kCVPixelFormatType_32BGRA, W, H, 1, &cerr);
            VTPixelTransferSessionTransferImage(s, nv12, bgra.pb);
            run_case(s, "BGRA caller -> NV12", bgra.pb, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, W, H, 0);
            run_case(s, "BGRA caller -> I420 caller", bgra.pb, kCVPixelFormatType_420YpCbCr8Planar, W, H, 1);
            int before = gReleased;
            free_dst(&i420); free_dst(&bgra);
            printf("  release callbacks fired when the wrapping CVPixelBuffers were released: %d of 2\n", gReleased - before);
        }
        {   // plain memcpy of the NV12 planes out of a locked IOSurface, for scale (alternating two frames)
            uint8_t *out = malloc((size_t)W * H * 3 / 2);
            CVPixelBufferRef two[2] = { nv12, make_frame(W, H, 17, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) };
            volatile uint64_t sink = 0;
            double t0 = now_ms();
            for (int i = 0; i < 40; i++) {
                CVPixelBufferRef f = two[i & 1];
                CVPixelBufferLockBaseAddress(f, kCVPixelBufferLock_ReadOnly);
                for (int p = 0; p < 2; p++) {
                    const uint8_t *b = CVPixelBufferGetBaseAddressOfPlane(f, (size_t)p); size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(f, (size_t)p);
                    size_t rows = CVPixelBufferGetHeightOfPlane(f, (size_t)p);
                    uint8_t *o = out + (p ? (size_t)W * H : 0);
                    for (size_t r = 0; r < rows; r++) memcpy(o + r * W, b + r * bpr, W);
                }
                CVPixelBufferUnlockBaseAddress(f, kCVPixelBufferLock_ReadOnly);
                sink += out[(size_t)i * 4099] + out[(size_t)W * H + i];
            }
            printf("  reference: lock + per-row memcpy of the NV12 planes to malloc memory: %.3f ms per 1080p frame (sink %llu)\n", (now_ms() - t0) / 40, (unsigned long long)sink);
            CVPixelBufferRelease(two[1]); free(out);
        }

        printf("\n[2] which YCbCr matrix does NV12 -> BGRA use?\n");
        matrix_case(s, "source tagged 709", 1920, 1080, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        matrix_case(s, "source tagged 601", 1920, 1080, kCVImageBufferYCbCrMatrix_ITU_R_601_4);
        matrix_case(s, "source untagged 1080p", 1920, 1080, NULL);
        matrix_case(s, "source untagged 480p", 640, 480, NULL);

        printf("\n[3] scaling modes and destination colour properties\n");
        {
            CFStringRef modes[] = { kVTScalingMode_Normal, kVTScalingMode_Letterbox, kVTScalingMode_Trim, kVTScalingMode_CropSourceToCleanAperture };
            const char *names[] = { "Normal", "Letterbox", "Trim", "CropSourceToCleanAperture" };
            for (int m = 0; m < 4; m++) for (int cm = 0; cm < 2; cm++) {
                VTPixelTransferSessionRef fs = NULL;                      // fresh session: property set before first use
                VTPixelTransferSessionCreate(NULL, &fs);
                OSStatus ps = VTSessionSetProperty(fs, kVTPixelTransferPropertyKey_ScalingMode, modes[m]);
                CVReturn cerr; Dst d = make_dst(kCVPixelFormatType_32BGRA, 1000, 1000, cm, &cerr);
                st = VTPixelTransferSessionTransferImage(fs, nv12, d.pb);
                CVPixelBufferLockBaseAddress(d.pb, kCVPixelBufferLock_ReadOnly);
                const uint8_t *base = CVPixelBufferGetBaseAddress(d.pb); size_t bpr = CVPixelBufferGetBytesPerRow(d.pb);
                const uint8_t *top = base + 10 * bpr + 500 * 4, *mid = base + 500 * bpr + 500 * 4;
                int blackRows = 0; for (int r = 0; r < 1000; r++) { const uint8_t *q = base + r * bpr + 500 * 4; if (q[0] < 8 && q[1] < 8 && q[2] < 8) blackRows++; }
                CGRect cr = CVImageBufferGetCleanRect(d.pb);
                CFTypeRef par = CVBufferCopyAttachment(d.pb, kCVImageBufferPixelAspectRatioKey, NULL); char pb_[120];
                printf("  ScalingMode=%-26s dst=%-9s set=%d transfer(1920x1080 -> 1000x1000)=%d  black rows in column 500: %4d  pixel(500,10)=(%d,%d,%d) pixel(500,500)=(%d,%d,%d)  cleanRect=%.0fx%.0f@%.0f,%.0f  PAR=%s\n",
                       names[m], cm ? "caller" : "IOSurface", (int)ps, (int)st, blackRows, top[2], top[1], top[0], mid[2], mid[1], mid[0],
                       cr.size.width, cr.size.height, cr.origin.x, cr.origin.y, par ? cfstr(par, pb_, sizeof pb_) : "(none)");
                if (par) CFRelease(par);
                CVPixelBufferUnlockBaseAddress(d.pb, kCVPixelBufferLock_ReadOnly);
                free_dst(&d);
                VTPixelTransferSessionInvalidate(fs); CFRelease(fs);
            }
            {   // changing the mode between transfers of the SAME geometry on one session
                VTPixelTransferSessionRef fs = NULL; VTPixelTransferSessionCreate(NULL, &fs);
                CFStringRef seq[] = { NULL, kVTScalingMode_Normal, kVTScalingMode_Letterbox, kVTScalingMode_Normal, kVTScalingMode_Letterbox, NULL };
                const char *sn[] = { "(default)", "Normal", "Letterbox", "Normal", "Letterbox", "(reset to NULL)" };
                printf("  one session, mode changed between transfers (expect 0 / 0 / 438 / 0 / 438 / 0 black rows):");
                for (int i = 0; i < 6; i++) {
                    if (i) VTSessionSetProperty(fs, kVTPixelTransferPropertyKey_ScalingMode, seq[i]);
                    CVReturn cerr; Dst d = make_dst(kCVPixelFormatType_32BGRA, 1000, 1000, 1, &cerr);
                    VTPixelTransferSessionTransferImage(fs, nv12, d.pb);
                    int blackRows = 0; for (int r = 0; r < 1000; r++) { const uint8_t *q = d.mem + ((size_t)r * 1000 + 500) * 4; if (q[0] < 8 && q[1] < 8 && q[2] < 8) blackRows++; }
                    printf(" %s=%d", sn[i], blackRows);
                    free_dst(&d);
                }
                printf("\n");
                VTPixelTransferSessionInvalidate(fs); CFRelease(fs);
            }
            {   // the same property set on a session that has ALREADY transferred images (session `s` above)
                OSStatus ps = VTSessionSetProperty(s, kVTPixelTransferPropertyKey_ScalingMode, kVTScalingMode_Letterbox);
                CVReturn cerr; Dst d = make_dst(kCVPixelFormatType_32BGRA, 1000, 1000, 1, &cerr);
                st = VTPixelTransferSessionTransferImage(s, nv12, d.pb);
                int blackRows = 0; for (int r = 0; r < 1000; r++) { const uint8_t *q = d.mem + ((size_t)r * 1000 + 500) * 4; if (q[0] < 8 && q[1] < 8 && q[2] < 8) blackRows++; }
                CFTypeRef cur = NULL; VTSessionCopyProperty(s, kVTPixelTransferPropertyKey_ScalingMode, NULL, &cur); char b[64];
                printf("  ScalingMode=Letterbox set on the already-used session: set=%d transfer=%d black rows in column 500: %d (438 expected if honoured); property reads back as %s\n",
                       (int)ps, (int)st, blackRows, cur ? cfstr(cur, b, sizeof b) : "(null)");
                if (cur) CFRelease(cur);
                free_dst(&d);
            }
            VTSessionSetProperty(s, kVTPixelTransferPropertyKey_ScalingMode, NULL);
            printf("  set DownsamplingMode=Average -> %d\n", (int)VTSessionSetProperty(s, kVTPixelTransferPropertyKey_DownsamplingMode, kVTDownsamplingMode_Average));
            printf("  set RealTime=true -> %d\n", (int)VTSessionSetProperty(s, kVTPixelTransferPropertyKey_RealTime, kCFBooleanTrue));
            // destination matrix: does NV12(709) -> NV12 with DestinationYCbCrMatrix=601 change the samples?
            CVReturn cerr; Dst a = make_dst(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, W, H, 1, &cerr), b = make_dst(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, W, H, 1, &cerr);
            VTPixelTransferSessionTransferImage(s, nv12, a.pb);
            OSStatus ps = VTSessionSetProperty(s, kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4);
            double t0 = now_ms();
            st = VTPixelTransferSessionTransferImage(s, nv12, b.pb);
            double dt = now_ms() - t0;
            size_t diff = 0; for (size_t i = 0; i < a.memSize; i += 7) if (a.mem[i] != b.mem[i]) diff++;
            char buf[64]; CFTypeRef dm = CVBufferCopyAttachment(b.pb, kCVImageBufferYCbCrMatrixKey, NULL);
            printf("  DestinationYCbCrMatrix=601 (set=%d): NV12(709)->NV12 status=%d, %.2f ms, samples changed vs plain copy: %zu of %zu checked, dst matrix tag=%s\n",
                   (int)ps, (int)st, dt, diff, a.memSize / 7, dm ? cfstr(dm, buf, sizeof buf) : "(none)");
            if (dm) CFRelease(dm);
            VTSessionSetProperty(s, kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, NULL);
            ps = VTSessionSetProperty(s, kVTPixelTransferPropertyKey_DestinationColorPrimaries, kCVImageBufferColorPrimaries_P3_D65);
            t0 = now_ms();
            st = VTPixelTransferSessionTransferImage(s, nv12, b.pb);
            dt = now_ms() - t0;
            diff = 0; for (size_t i = 0; i < a.memSize; i += 7) if (a.mem[i] != b.mem[i]) diff++;
            printf("  DestinationColorPrimaries=P3_D65 (set=%d): NV12(709)->NV12 status=%d, %.2f ms, samples changed: %zu of %zu checked\n", (int)ps, (int)st, dt, diff, a.memSize / 7);
            VTSessionSetProperty(s, kVTPixelTransferPropertyKey_DestinationColorPrimaries, NULL);
            free_dst(&a); free_dst(&b);
        }
        VTPixelTransferSessionInvalidate(s); CFRelease(s);

        printf("\n[4] VTPixelRotationSession\n");
        {
            VTPixelRotationSessionRef r = NULL;
            st = VTPixelRotationSessionCreate(NULL, &r);
            printf("  create -> %d\n", (int)st);
            // put a bright marker in the top-left 64x64 of an otherwise untouched frame
            CVPixelBufferRef src = make_frame(W, H, 3, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            CVPixelBufferLockBaseAddress(src, 0);
            uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(src, 0); size_t ys = CVPixelBufferGetBytesPerRowOfPlane(src, 0);
            for (int rr = 0; rr < H; rr++) memset(y + rr * ys, 30, W);
            for (int rr = 0; rr < 64; rr++) memset(y + rr * ys, 250, 64);
            CVPixelBufferUnlockBaseAddress(src, 0);
            CVPixelBufferRef src2 = make_frame(W, H, 17, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);   // alternate source for timing
            struct { CFStringRef rot; const char *n; int dw, dh; int fh, fv; OSType f; int caller; } cases[] = {
                { kVTRotation_CW90, "CW90", H, W, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_180, "180", W, H, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_CCW90, "CCW90", H, W, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_0, "0 + flipH", W, H, 1, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_0, "0 + flipV", W, H, 0, 1, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_CW90, "CW90 wrong dst size", W, H, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
                { kVTRotation_CW90, "CW90 -> BGRA", H, W, 0, 0, kCVPixelFormatType_32BGRA, 0 },
                { kVTRotation_CW90, "CW90 -> caller NV12", H, W, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 1 },
                { kVTRotation_CW90, "CW90 scaled dst", 540, 960, 0, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, 0 },
            };
            for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
                VTSessionSetProperty(r, kVTPixelRotationPropertyKey_Rotation, cases[i].rot);
                VTSessionSetProperty(r, kVTPixelRotationPropertyKey_FlipHorizontalOrientation, cases[i].fh ? kCFBooleanTrue : kCFBooleanFalse);
                VTSessionSetProperty(r, kVTPixelRotationPropertyKey_FlipVerticalOrientation, cases[i].fv ? kCFBooleanTrue : kCFBooleanFalse);
                CVReturn cerr; Dst d = make_dst(cases[i].f, cases[i].dw, cases[i].dh, cases[i].caller, &cerr);
                double t0 = now_ms();
                st = VTPixelRotationSessionRotateImage(r, src, d.pb);
                double first = now_ms() - t0, avg = 0;
                if (st == noErr) { t0 = now_ms(); for (int k = 0; k < 20; k++) VTPixelRotationSessionRotateImage(r, (k & 1) ? src2 : src, d.pb); avg = (now_ms() - t0) / 20; VTPixelRotationSessionRotateImage(r, src, d.pb); }
                char where[32] = "-";
                if (st == noErr && cases[i].f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) {
                    CVPixelBufferLockBaseAddress(d.pb, kCVPixelBufferLock_ReadOnly);
                    const uint8_t *dy = CVPixelBufferGetBaseAddressOfPlane(d.pb, 0); size_t dys = CVPixelBufferGetBytesPerRowOfPlane(d.pb, 0);
                    int dw = cases[i].dw, dh = cases[i].dh, m = dw < 400 ? 8 : 16;
                    int tl = dy[m * dys + m] > 128, trc = dy[m * dys + (dw - 1 - m)] > 128, bl = dy[(dh - 1 - m) * dys + m] > 128, br = dy[(dh - 1 - m) * dys + (dw - 1 - m)] > 128;
                    snprintf(where, sizeof where, "%s", tl ? "top-left" : trc ? "top-right" : bl ? "bottom-left" : br ? "bottom-right" : "nowhere");
                    CVPixelBufferUnlockBaseAddress(d.pb, kCVPixelBufferLock_ReadOnly);
                }
                printf("  %-22s dst %4dx%-4d status=%-6d first=%6.2f ms steady=%5.2f ms  top-left marker now at: %s\n", cases[i].n, cases[i].dw, cases[i].dh, (int)st, first, avg, where);
                free_dst(&d);
            }
            CVPixelBufferRelease(src); CVPixelBufferRelease(src2);
            VTPixelRotationSessionInvalidate(r); CFRelease(r);
        }

        printf("\n[5] VTCreateCGImageFromCVPixelBuffer\n");
        {
            CGImageRef img = NULL;
            double t0 = now_ms();
            st = VTCreateCGImageFromCVPixelBuffer(nv12, NULL, &img);
            printf("  NV12 1080p -> %d in %.2f ms", (int)st, now_ms() - t0);
            if (img) { printf("  CGImage %zux%zu bpp=%zu", CGImageGetWidth(img), CGImageGetHeight(img), CGImageGetBitsPerPixel(img)); CGImageRelease(img); }
            printf("\n");
            img = NULL; st = VTCreateCGImageFromCVPixelBuffer(p010, NULL, &img);
            printf("  P010 1080p -> %d", (int)st);
            if (img) { printf("  CGImage %zux%zu bpp=%zu", CGImageGetWidth(img), CGImageGetHeight(img), CGImageGetBitsPerPixel(img)); CGImageRelease(img); }
            printf("\n");
        }
        CVPixelBufferRelease(nv12); CVPixelBufferRelease(p010);
    }
    return 0;
}
