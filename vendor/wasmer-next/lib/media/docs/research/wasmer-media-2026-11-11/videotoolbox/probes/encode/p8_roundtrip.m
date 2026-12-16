// Probe 8: round trip. Encode with VTCompressionSession, reduce the output to what a guest would
// receive (description bytes + per-chunk bytes/timestamp/key flag), rebuild everything from those
// bytes, decode with VTDecompressionSession, and compare each decoded frame with its source (PSNR).
// Also reports the colour information on the encoder's format description and on decoded buffers.
#import "vtcommon.h"
#import "spsparse.h"

#define FPS 30
typedef struct { CVPixelBufferRef frames[256]; OSStatus status[256]; VTDecodeInfoFlags flags[256]; int order[256]; int n; int errs; OSStatus firstErr; } Decoded;

static void decode_cb(void *refcon, void *frameRefcon, OSStatus status, VTDecodeInfoFlags flags, CVImageBufferRef img, CMTime pts, CMTime dur) {
    Decoded *d = refcon;
    int idx = (int)llround(CMTimeGetSeconds(pts) * FPS);
    if (status != noErr) { d->errs++; if (d->firstErr == noErr) d->firstErr = status; }
    if (idx >= 0 && idx < 256) { d->status[idx] = status; d->flags[idx] = flags; if (img) d->frames[idx] = CVPixelBufferRetain(img); }
    if (d->n < 256) d->order[d->n] = idx;
    d->n++;
}

static double psnr_plane(const uint8_t *a, size_t as, const uint8_t *b, size_t bs, int w, int h, bool sixteen, int shift) {
    double se = 0;
    for (int y = 0; y < h; y++) {
        if (sixteen) { const uint16_t *ra = (const uint16_t *)(a + y * as), *rb = (const uint16_t *)(b + y * bs); for (int x = 0; x < w; x++) { double d = (double)(ra[x] >> shift) - (double)(rb[x] >> shift); se += d * d; } }
        else { const uint8_t *ra = a + y * as, *rb = b + y * bs; for (int x = 0; x < w; x++) { double d = (double)ra[x] - (double)rb[x]; se += d * d; } }
    }
    double mse = se / ((double)w * h), peak = sixteen ? (double)((1 << (16 - shift)) - 1) : 255.0;
    return mse <= 0 ? 99.0 : 10 * log10(peak * peak / mse);
}
// PSNR of one plane of two pixel buffers of the same format.
static double psnr_buffers(CVPixelBufferRef a, CVPixelBufferRef b, int plane) {
    OSType fa = CVPixelBufferGetPixelFormatType(a), fb = CVPixelBufferGetPixelFormatType(b);
    if (fa != fb) return -1;
    bool sixteen = fa == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange || fa == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange;
    CVPixelBufferLockBaseAddress(a, kCVPixelBufferLock_ReadOnly); CVPixelBufferLockBaseAddress(b, kCVPixelBufferLock_ReadOnly);
    int w = (int)CVPixelBufferGetWidthOfPlane(a, plane), h = (int)CVPixelBufferGetHeightOfPlane(a, plane);
    if (plane == 1 && CVPixelBufferGetPlaneCount(a) == 2) w *= 2; // interleaved CbCr: treat as 2w samples per row (for the tri-planar alpha format plane 1 is also CbCr)
    if (plane == 1 && CVPixelBufferGetPlaneCount(a) == 3) w *= 2;
    double p = psnr_plane(CVPixelBufferGetBaseAddressOfPlane(a, plane), CVPixelBufferGetBytesPerRowOfPlane(a, plane), CVPixelBufferGetBaseAddressOfPlane(b, plane), CVPixelBufferGetBytesPerRowOfPlane(b, plane), w, h, sixteen, 6);
    CVPixelBufferUnlockBaseAddress(a, kCVPixelBufferLock_ReadOnly); CVPixelBufferUnlockBaseAddress(b, kCVPixelBufferLock_ReadOnly);
    return p;
}
static NSString *colour_of(NSDictionary *d) {
    NSData *mdcv = d[(id)kCVImageBufferMasteringDisplayColorVolumeKey], *cll = d[(id)kCVImageBufferContentLightLevelInfoKey];
    return [NSString stringWithFormat:@"primaries=%@ transfer=%@ matrix=%@%@%@", d[(id)kCVImageBufferColorPrimariesKey] ?: @"-", d[(id)kCVImageBufferTransferFunctionKey] ?: @"-", d[(id)kCVImageBufferYCbCrMatrixKey] ?: @"-",
            mdcv ? [NSString stringWithFormat:@" MDCV(%lu bytes)=%@", (unsigned long)mdcv.length, hexn(mdcv.bytes, mdcv.length, 24)] : @"", cll ? [NSString stringWithFormat:@" CLL(%lu bytes)=%@", (unsigned long)cll.length, hexn(cll.bytes, cll.length, 4)] : @""];
}

typedef struct {
    const char *label; CMVideoCodecType codec; int kind; bool ll; int w, h, n, bitrate;
    OSType srcFmt; bool reorder; bool closedGop;
    int colourMode;  // 0 = session properties BT.709 ; 1 = attachments on source buffers (BT.601 / SMPTE-C) only ; 2 = none at all ; 3 = BT.2020 PQ + MDCV + CLL via session properties
    CFStringRef profile;
} Case;

static void run_case(Case cs) {
    @autoreleasepool {
        bool hevc = cs.codec != 'avc1';
        printf("\n== %s: %dx%d %d frames, source %s, reorder=%d ==\n", cs.label, cs.w, cs.h, cs.n, fcc(cs.srcFmt), cs.reorder);
        // ---- source ----
        FrameRing ring = ring_make(cs.w, cs.h, cs.srcFmt, true, cs.n);
        if (cs.colourMode == 1) for (int i = 0; i < ring.n; i++) {
            CVBufferSetAttachment(ring.bufs[i], kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_SMPTE_C, kCVAttachmentMode_ShouldPropagate);
            CVBufferSetAttachment(ring.bufs[i], kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
            CVBufferSetAttachment(ring.bufs[i], kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVAttachmentMode_ShouldPropagate);
        }
        // ---- encode ----
        NSMutableDictionary *spec = enc_spec((EncKind)cs.kind);
        if (cs.ll) spec[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        NSMutableArray *props = [NSMutableArray arrayWithArray:@[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, cs.reorder ? @YES : @NO], @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @15],
            @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @(FPS)], @[(id)kVTCompressionPropertyKey_AverageBitRate, @(cs.bitrate)] ]];
        if (cs.profile) [props addObject:@[(id)kVTCompressionPropertyKey_ProfileLevel, (id)cs.profile]];
        if (cs.closedGop) [props addObject:@[(id)kVTCompressionPropertyKey_AllowOpenGOP, @NO]];
        uint8_t mdcv[24], cll[4] = {0x03, 0xe8, 0x01, 0x90}; // MaxCLL 1000, MaxFALL 400 (big-endian)
        for (int i = 0; i < 24; i++) mdcv[i] = (uint8_t)(0x10 + i);
        if (cs.colourMode == 0) { [props addObject:@[(id)kVTCompressionPropertyKey_ColorPrimaries, (id)kCVImageBufferColorPrimaries_ITU_R_709_2]]; [props addObject:@[(id)kVTCompressionPropertyKey_TransferFunction, (id)kCVImageBufferTransferFunction_ITU_R_709_2]]; [props addObject:@[(id)kVTCompressionPropertyKey_YCbCrMatrix, (id)kCVImageBufferYCbCrMatrix_ITU_R_709_2]]; }
        if (cs.colourMode == 3) { [props addObject:@[(id)kVTCompressionPropertyKey_ColorPrimaries, (id)kCVImageBufferColorPrimaries_ITU_R_2020]]; [props addObject:@[(id)kVTCompressionPropertyKey_TransferFunction, (id)kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ]]; [props addObject:@[(id)kVTCompressionPropertyKey_YCbCrMatrix, (id)kCVImageBufferYCbCrMatrix_ITU_R_2020]];
            [props addObject:@[(id)kVTCompressionPropertyKey_MasteringDisplayColorVolume, [NSData dataWithBytes:mdcv length:24]]]; [props addObject:@[(id)kVTCompressionPropertyKey_ContentLightLevelInfo, [NSData dataWithBytes:cll length:4]]]; }
        Collector c; collector_init(&c, true); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(cs.w, cs.h, cs.codec, spec, nil, props, &c, &st, &nf, false);
        if (!s) { ring_free(&ring); collector_free(&c); return; }
        for (int i = 0; i < cs.n; i++) encode_idx(s, ring.bufs[i], i, FPS, nil, NULL);
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        printf("  encoder=%s outputs=%d\n", prop_str(s, kVTCompressionPropertyKey_EncoderID), c.count);
        close_session(s);
        // ---- reduce to "what the guest gets": description bytes + chunks ----
        CMFormatDescriptionRef encFd = NULL; NSMutableArray *chunks = [NSMutableArray array]; size_t total = 0;
        for (int i = 0; i < c.count; i++) { OutRec *r = &c.recs[i]; if (!r->sbuf) continue; if (!encFd) encFd = CMSampleBufferGetFormatDescription(r->sbuf);
            NSData *b = sample_bytes(r->sbuf); total += b.length;
            [chunks addObject:@{@"bytes": b, @"src": @(r->src_index), @"key": @(r->not_sync != 1)}]; }
        if (!encFd) { printf("  no output\n"); ring_free(&ring); collector_free(&c); return; }
        NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(encFd);
        NSString *atomName = hevc ? @"hvcC" : @"avcC";
        NSData *desc = ext[(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms][atomName];
        printf("  encoder format description: subtype=%s %s FullRangeVideo=%s BitsPerComponent=%s ContainsAlphaChannel=%s ; %s=%lu bytes ; %lu chunks, %zu bytes\n", fcc(CMFormatDescriptionGetMediaSubType(encFd)), [colour_of(ext) UTF8String],
               [[ext[(id)kCMFormatDescriptionExtension_FullRangeVideo] description] UTF8String], [[ext[(id)kCMFormatDescriptionExtension_BitsPerComponent] description] UTF8String], [[ext[(id)kCMFormatDescriptionExtension_ContainsAlphaChannel] description] UTF8String],
               atomName.UTF8String, (unsigned long)desc.length, (unsigned long)chunks.count, total);
        // ---- what the bitstream itself says (SPS VUI), independent of CoreMedia extensions ----
        size_t psCount = 0; int nalLen = 0; const uint8_t *psPtr[16]; size_t psLen[16];
        if (hevc) CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(encFd, 0, NULL, NULL, &psCount, &nalLen); else CMVideoFormatDescriptionGetH264ParameterSetAtIndex(encFd, 0, NULL, NULL, &psCount, &nalLen);
        if (psCount > 16) psCount = 16;
        for (size_t i = 0; i < psCount; i++) { if (hevc) CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(encFd, i, &psPtr[i], &psLen[i], NULL, NULL); else CMVideoFormatDescriptionGetH264ParameterSetAtIndex(encFd, i, &psPtr[i], &psLen[i], NULL, NULL); }
        for (size_t i = 0; i < psCount; i++) {
            int t = hevc ? (psPtr[i][0] >> 1) & 0x3f : psPtr[i][0] & 0x1f; int layer = hevc ? (((psPtr[i][0] & 1) << 5) | (psPtr[i][1] >> 3)) : 0;
            if ((hevc && t == 33 && layer == 0) || (!hevc && t == 7)) { SpsInfo si = hevc ? parse_hevc_sps(psPtr[i], psLen[i]) : parse_h264_sps(psPtr[i], psLen[i]); printf("  bitstream SPS: %s\n", sps_str(&si, hevc)); }
        }
        // ---- SEI messages carried in-band in the first (key) chunk and inside the description record ----
        {
            NSData *b0 = chunks[0][@"bytes"]; const uint8_t *q = b0.bytes; size_t off = 0; NSMutableString *sei = [NSMutableString string];
            while (off + 4 <= b0.length) { uint32_t len = (q[off] << 24) | (q[off + 1] << 16) | (q[off + 2] << 8) | q[off + 3]; off += 4; if (len < 2 || off + len > b0.length) break;
                int t = hevc ? (q[off] >> 1) & 0x3f : q[off] & 0x1f;
                if ((hevc && (t == 39 || t == 40)) || (!hevc && t == 6)) { size_t i = off + (hevc ? 2 : 1), end = off + len;
                    while (i + 2 < end) { int pt = 0, ps = 0; while (i < end && q[i] == 0xff) { pt += 255; i++; } pt += q[i++]; while (i < end && q[i] == 0xff) { ps += 255; i++; } ps += q[i++]; [sei appendFormat:@"%d(%d bytes) ", pt, ps]; i += ps; if (i < end && q[i] == 0x80) break; } }
                off += len; }
            NSMutableString *psTypes = [NSMutableString string];
            for (size_t i = 0; i < psCount; i++) [psTypes appendFormat:@"%d ", hevc ? (psPtr[i][0] >> 1) & 0x3f : psPtr[i][0] & 0x1f];
            printf("  SEI payload types in the first chunk: [%s] ; NAL types inside the description record: [%s]  (HEVC: 137 = mastering display, 144 = content light level; 39 = prefix SEI NAL)\n", sei.UTF8String, psTypes.UTF8String);
        }
        // ---- four decoder inputs ----
        //  A: description bytes only (CMVideoFormatDescriptionCreate + the avcC/hvcC atom)
        //  B: the encoder's own CMFormatDescription (all extensions)
        //  C: CMVideoFormatDescriptionCreateFrom{H264,HEVC}ParameterSets over the extracted parameter sets
        //  D: description bytes + extensions a host could derive from a WebCodecs-style config (colour, range, alpha, HDR blobs)
        static const char *pathName[] = { "description bytes only", "encoder's format description", "CreateFrom...ParameterSets", "description bytes + host-supplied extensions" };
        for (int path = 0; path < 4; path++) {
            CMFormatDescriptionRef fd = NULL;
            if (path == 0 || path == 3) {
                NSMutableDictionary *e = [NSMutableDictionary dictionaryWithDictionary:@{ (id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms: @{ atomName: desc } }];
                if (path == 3) for (id k in @[ (id)kCMFormatDescriptionExtension_ColorPrimaries, (id)kCMFormatDescriptionExtension_TransferFunction, (id)kCMFormatDescriptionExtension_YCbCrMatrix, (id)kCMFormatDescriptionExtension_FullRangeVideo,
                                               (id)kCMFormatDescriptionExtension_ContainsAlphaChannel, (id)kCMFormatDescriptionExtension_AlphaChannelMode, (id)kCMFormatDescriptionExtension_MasteringDisplayColorVolume, (id)kCMFormatDescriptionExtension_ContentLightLevelInfo, (id)kCMFormatDescriptionExtension_BitsPerComponent ])
                    if (ext[k]) e[k] = ext[k];
                OSStatus fs = CMVideoFormatDescriptionCreate(NULL, CMFormatDescriptionGetMediaSubType(encFd), cs.w, cs.h, (CFDictionaryRef)e, &fd);
                if (fs != noErr) { printf("  [%c] CMVideoFormatDescriptionCreate -> %s\n", 'A' + path, vt_err_name(fs)); continue; }
            } else if (path == 2) {
                OSStatus fs = hevc ? CMVideoFormatDescriptionCreateFromHEVCParameterSets(NULL, psCount, psPtr, psLen, 4, NULL, &fd) : CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, psCount, psPtr, psLen, 4, &fd);
                if (fs != noErr) { printf("  [C] CreateFrom%sParameterSets(%zu sets) -> %s\n", hevc ? "HEVC" : "H264", psCount, vt_err_name(fs)); continue; }
                NSDictionary *ce = (NSDictionary *)CMFormatDescriptionGetExtensions(fd);
                printf("  [C] format description built from parameter sets: subtype=%s %s FullRangeVideo=%s ContainsAlphaChannel=%s\n", fcc(CMFormatDescriptionGetMediaSubType(fd)), [colour_of(ce) UTF8String], [[ce[(id)kCMFormatDescriptionExtension_FullRangeVideo] description] UTF8String], [[ce[(id)kCMFormatDescriptionExtension_ContainsAlphaChannel] description] UTF8String]);
            } else fd = (CMFormatDescriptionRef)CFRetain(encFd);
            // native output format: a decoder with no pixel format request, first chunk only
            { Decoded *nd = calloc(1, sizeof(Decoded)); VTDecompressionOutputCallbackRecord ncb = { decode_cb, nd }; VTDecompressionSessionRef ns = NULL;
              if (VTDecompressionSessionCreate(NULL, fd, NULL, (CFDictionaryRef)@{ (id)kCVPixelBufferIOSurfacePropertiesKey: @{} }, &ncb, &ns) == noErr) {
                  NSDictionary *ch = chunks[0]; NSData *b = ch[@"bytes"]; CMBlockBufferRef bb = NULL; CMBlockBufferCreateWithMemoryBlock(NULL, NULL, b.length, NULL, NULL, 0, b.length, kCMBlockBufferAssureMemoryNowFlag, &bb); CMBlockBufferReplaceDataBytes(b.bytes, bb, 0, b.length);
                  CMSampleTimingInfo ti = { CMTimeMake(1, FPS), CMTimeMake([ch[@"src"] intValue], FPS), kCMTimeInvalid }; size_t sz = b.length; CMSampleBufferRef sb = NULL; CMSampleBufferCreateReady(NULL, bb, fd, 1, 1, &ti, 1, &sz, &sb);
                  VTDecompressionSessionDecodeFrame(ns, sb, 0, NULL, NULL); VTDecompressionSessionWaitForAsynchronousFrames(ns);
                  CVPixelBufferRef f0 = NULL; for (int i = 0; i < 256; i++) if (nd->frames[i]) { f0 = nd->frames[i]; break; }
                  printf("  [%c %s] native decoder output (no pixel format requested): %s iosurface=%s usingHW=%s\n", 'A' + path, pathName[path], f0 ? fcc(CVPixelBufferGetPixelFormatType(f0)) : "none", f0 && CVPixelBufferGetIOSurface(f0) ? "YES" : "no",
                         ({ CFTypeRef v = NULL; VTSessionCopyProperty(ns, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &v); const char *r = v ? (CFBooleanGetValue(v) ? "1" : "0") : "?"; if (v) CFRelease(v); r; }));
                  CFRelease(sb); CFRelease(bb); VTDecompressionSessionInvalidate(ns); CFRelease(ns);
              }
              for (int i = 0; i < 256; i++) if (nd->frames[i]) CVPixelBufferRelease(nd->frames[i]); free(nd); }
            Decoded *d = calloc(1, sizeof(Decoded));
            VTDecompressionOutputCallbackRecord cb = { decode_cb, d };
            // request the source's own pixel format so that planes can be compared directly (BGRA sources: compare in the alpha tri-planar format)
            OSType want = cs.srcFmt == kCVPixelFormatType_32BGRA ? kCVPixelFormatType_420YpCbCr8VideoRange_8A_TriPlanar : cs.srcFmt;
            NSDictionary *dst = @{ (id)kCVPixelBufferPixelFormatTypeKey: @(want), (id)kCVPixelBufferIOSurfacePropertiesKey: @{} };
            VTDecompressionSessionRef ds = NULL;
            OSStatus dsst = VTDecompressionSessionCreate(NULL, fd, NULL, (CFDictionaryRef)dst, &cb, &ds);
            if (dsst != noErr) { printf("  [%c] VTDecompressionSessionCreate -> %s\n", 'A' + path, vt_err_name(dsst)); CFRelease(fd); free(d); continue; }
            OSStatus firstDecodeErr = noErr;
            for (NSDictionary *ch in chunks) {
                NSData *b = ch[@"bytes"]; int src = [ch[@"src"] intValue];
                CMBlockBufferRef bb = NULL;
                CMBlockBufferCreateWithMemoryBlock(NULL, NULL, b.length, NULL, NULL, 0, b.length, kCMBlockBufferAssureMemoryNowFlag, &bb);
                CMBlockBufferReplaceDataBytes(b.bytes, bb, 0, b.length);
                CMSampleTimingInfo ti = { CMTimeMake(1, FPS), CMTimeMake(src, FPS), kCMTimeInvalid };
                size_t sz = b.length; CMSampleBufferRef sb = NULL;
                CMSampleBufferCreateReady(NULL, bb, fd, 1, 1, &ti, 1, &sz, &sb);
                VTDecodeInfoFlags info = 0;
                OSStatus r = VTDecompressionSessionDecodeFrame(ds, sb, 0, NULL, &info);
                if (r != noErr && firstDecodeErr == noErr) firstDecodeErr = r;
                CFRelease(sb); CFRelease(bb);
            }
            VTDecompressionSessionWaitForAsynchronousFrames(ds);
            // ---- compare ----
            double minY = 1e9, sumY = 0, minC = 1e9, minA = 1e9, sumMis = 0; int cmp = 0, missing = 0; OSType outFmt = 0; NSDictionary *att = nil;
            for (int i = 0; i < cs.n; i++) {
                if (!d->frames[i]) { missing++; continue; }
                if (!outFmt) { outFmt = CVPixelBufferGetPixelFormatType(d->frames[i]); att = [(id)CVBufferCopyAttachments(d->frames[i], kCVAttachmentMode_ShouldPropagate) autorelease]; }
                if (cs.srcFmt == kCVPixelFormatType_32BGRA) {
                    // alpha only: plane 2 of the decoded tri-planar buffer against the source BGRA alpha bytes
                    CVPixelBufferRef a = d->frames[i], b = ring.bufs[i];
                    if (CVPixelBufferGetPlaneCount(a) < 3) continue;
                    CVPixelBufferLockBaseAddress(a, kCVPixelBufferLock_ReadOnly); CVPixelBufferLockBaseAddress(b, kCVPixelBufferLock_ReadOnly);
                    const uint8_t *pa = CVPixelBufferGetBaseAddressOfPlane(a, 2), *pb = CVPixelBufferGetBaseAddress(b); size_t sa = CVPixelBufferGetBytesPerRowOfPlane(a, 2), sbr = CVPixelBufferGetBytesPerRow(b); double se = 0;
                    for (int y = 0; y < cs.h; y++) for (int x = 0; x < cs.w; x++) { double dd = (double)pa[y * sa + x] - (double)pb[y * sbr + 4 * x + 3]; se += dd * dd; }
                    double mse = se / ((double)cs.w * cs.h), p = mse <= 0 ? 99 : 10 * log10(255.0 * 255.0 / mse);
                    CVPixelBufferUnlockBaseAddress(a, kCVPixelBufferLock_ReadOnly); CVPixelBufferUnlockBaseAddress(b, kCVPixelBufferLock_ReadOnly);
                    if (p < minA) minA = p; cmp++;
                    continue;
                }
                double py = psnr_buffers(d->frames[i], ring.bufs[i], 0), pc = psnr_buffers(d->frames[i], ring.bufs[i], 1);
                double mis = psnr_buffers(d->frames[i], ring.bufs[(i + 2) % cs.n], 0); // control: wrong source frame
                if (py < 0) continue;
                if (py < minY) minY = py; sumY += py; if (pc < minC) minC = pc; sumMis += mis; cmp++;
            }
            NSMutableString *ord = [NSMutableString string]; bool display_order = true;
            for (int i = 0; i < d->n && i < 256; i++) { if (i < 16) [ord appendFormat:@"%d ", d->order[i]]; if (i > 0 && d->order[i] < d->order[i - 1]) display_order = false; }
            printf("  [%c %s] decode: firstDecodeFrameErr=%s callbacks=%d callbackErrors=%d (first %s) framesMissing=%d outputFormat=%s ; emitted in display order=%d (first 16 pts indexes: %s)\n", 'A' + path, pathName[path],
                   vt_err_name(firstDecodeErr), d->n, d->errs, vt_err_name(d->firstErr), missing, fcc(outFmt), display_order, ord.UTF8String);
            if (cs.srcFmt == kCVPixelFormatType_32BGRA) printf("         alpha plane PSNR over %d frames: min %.2f dB\n", cmp, minA);
            else printf("         PSNR over %d frames: luma min %.2f avg %.2f dB, chroma min %.2f dB ; control (decoded i vs source i+2): avg %.2f dB\n", cmp, minY, cmp ? sumY / cmp : 0, minC, cmp ? sumMis / cmp : 0);
            printf("         decoded buffer attachments: %s\n", [colour_of(att) UTF8String]);
            VTDecompressionSessionInvalidate(ds); CFRelease(ds); CFRelease(fd);
            for (int i = 0; i < 256; i++) if (d->frames[i]) CVPixelBufferRelease(d->frames[i]);
            free(d);
        }
        ring_free(&ring); collector_free(&c);
    }
}

int main(int argc, char **argv) {
    const OSType NV12 = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, NV12F = kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, P010 = kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange;
    Case cases[] = {
        {"h264-hw B-frames, colour via session properties (709)", 'avc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, true, false, 0, NULL},
        {"h264-sw B-frames, colour via session properties (709)", 'avc1', ENC_SW, false, 1280, 720, 30, 4000000, NV12, true, false, 0, NULL},
        {"hevc-hw B-frames (open GOP default), 709", 'hvc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, true, false, 0, NULL},
        {"hevc-hw B-frames, AllowOpenGOP=false, 709", 'hvc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, true, true, 0, NULL},
        {"hevc-sw B-frames, 709", 'hvc1', ENC_SW, false, 1280, 720, 30, 4000000, NV12, true, false, 0, NULL},
        {"h264-ll (low-latency), 709", 'avc1', ENC_ANY, true, 1280, 720, 30, 4000000, NV12, false, false, 0, NULL},
        {"hevc-ll (low-latency), 709", 'hvc1', ENC_ANY, true, 1280, 720, 30, 4000000, NV12, false, false, 0, NULL},
        {"h264-hw, colour only as attachments on the source buffers (SMPTE-C / 601)", 'avc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, false, false, 1, NULL},
        {"hevc-hw, colour only as attachments on the source buffers (SMPTE-C / 601)", 'hvc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, false, false, 1, NULL},
        {"h264-hw, no colour information anywhere", 'avc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12, false, false, 2, NULL},
        {"h264-sw, no colour information anywhere", 'avc1', ENC_SW, false, 1280, 720, 30, 4000000, NV12, false, false, 2, NULL},
        {"h264-hw, full-range source (420f), 709", 'avc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12F, false, false, 0, NULL},
        {"hevc-hw, full-range source (420f), 709", 'hvc1', ENC_HW, false, 1280, 720, 30, 4000000, NV12F, false, false, 0, NULL},
        {"hevc-hw Main10, P010 source, BT.2020 PQ + MDCV + CLL", 'hvc1', ENC_HW, false, 1280, 720, 30, 6000000, P010, true, true, 3, kVTProfileLevel_HEVC_Main10_AutoLevel},
        {"hevc-sw Main10, P010 source, BT.2020 PQ + MDCV + CLL", 'hvc1', ENC_SW, false, 1280, 720, 30, 6000000, P010, false, false, 3, kVTProfileLevel_HEVC_Main10_AutoLevel},
        {"HEVC with alpha hw ('muxa'), BGRA source", 'muxa', ENC_HW, false, 640, 360, 20, 2000000, kCVPixelFormatType_32BGRA, false, false, 0, NULL},
        {"HEVC with alpha sw ('muxa'), BGRA source", 'muxa', ENC_SW, false, 640, 360, 20, 2000000, kCVPixelFormatType_32BGRA, false, false, 0, NULL},
    };
    int first = argc > 1 ? atoi(argv[1]) : 0, last = argc > 2 ? atoi(argv[2]) : (int)(sizeof cases / sizeof cases[0]) - 1;
    for (int i = first; i <= last && i < (int)(sizeof cases / sizeof cases[0]); i++) { run_case(cases[i]); fflush(stdout); }
    return 0;
}
