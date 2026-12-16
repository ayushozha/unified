// Probe 2: what an encoded sample looks like.
// Encodes 16 frames 640x360 with AllowFrameReordering=true (and once with false) on each of
// H.264 hw/sw and HEVC hw/sw, then dumps the format description, parameter sets, per-sample
// timestamps, attachments and NAL unit structure.
#import "vtcommon.h"

static void dump_format(CMFormatDescriptionRef fd, bool hevc) {
    CMVideoDimensions dim = CMVideoFormatDescriptionGetDimensions(fd);
    printf("  FMT mediaSubType=%s dims=%dx%d\n", fcc(CMFormatDescriptionGetMediaSubType(fd)), dim.width, dim.height);
    NSDictionary *ext = (NSDictionary *)CMFormatDescriptionGetExtensions(fd);
    for (NSString *k in [[ext allKeys] sortedArrayUsingSelector:@selector(compare:)]) {
        id v = ext[k];
        if ([k isEqualToString:(id)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms]) {
            for (NSString *atom in v) {
                NSData *d = v[atom];
                if (![d isKindOfClass:[NSData class]]) { printf("  FMT ext atoms[%s] = (non-data) %s\n", atom.UTF8String, [[d description] UTF8String]); continue; }
                const uint8_t *p = d.bytes;
                printf("  FMT ext atoms[%s] = %lu bytes: %s\n", atom.UTF8String, (unsigned long)d.length, [hexn(p, d.length, 48) UTF8String]);
                if ([atom isEqualToString:@"avcC"] && d.length >= 7)
                    printf("  FMT avcC: version=%d profile=%d compat=0x%02x level=%d lengthSizeMinusOne=%d numSPS=%d\n", p[0], p[1], p[2], p[3], p[4] & 3, p[5] & 0x1f);
                if ([atom isEqualToString:@"hvcC"] && d.length >= 23)
                    printf("  FMT hvcC: version=%d profile_space/tier/idc=0x%02x level_idc=%d chroma=%d bitDepthLuma=%d numTemporalLayers=%d temporalIdNested=%d lengthSizeMinusOne=%d numArrays=%d\n",
                           p[0], p[1], p[12], p[16] & 3, (p[17] & 7) + 8, (p[21] >> 3) & 7, (p[21] >> 2) & 1, p[21] & 3, p[22]);
            }
        } else {
            NSString *s = [[[v description] componentsSeparatedByCharactersInSet:[NSCharacterSet newlineCharacterSet]] componentsJoinedByString:@" "];
            if (s.length > 100) s = [[s substringToIndex:100] stringByAppendingString:@"..."];
            printf("  FMT ext %s = %s\n", k.UTF8String, s.UTF8String);
        }
    }
    size_t count = 0; int nalLen = 0;
    OSStatus st = hevc ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fd, 0, NULL, NULL, &count, &nalLen)
                       : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fd, 0, NULL, NULL, &count, &nalLen);
    printf("  PSETS getter -> %s count=%zu NALUnitHeaderLength=%d\n", vt_err_name(st), count, nalLen);
    for (size_t i = 0; i < count; i++) {
        const uint8_t *ps = NULL; size_t psn = 0;
        if (hevc) CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fd, i, &ps, &psn, NULL, NULL);
        else CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fd, i, &ps, &psn, NULL, NULL);
        int type = hevc ? (ps[0] >> 1) & 0x3f : ps[0] & 0x1f;
        printf("  PSET[%zu] nal_type=%d size=%zu bytes=%s\n", i, type, psn, [hexn(ps, psn, 40) UTF8String]);
    }
}

static void run(const char *label, CMVideoCodecType codec, EncKind kind, bool reorder, int nframes, bool verbose, bool lowLatency) {
    @autoreleasepool {
        bool hevc = codec == 'hvc1';
        printf("\n===== %s codec=%s %s reorder=%d =====\n", label, fcc(codec), kind_name(kind), reorder);
        Collector c; collector_init(&c, true);
        NSArray *props = @[
            @[(id)kVTCompressionPropertyKey_AllowFrameReordering, reorder ? @YES : @NO],
            @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @12],
            @[(id)kVTCompressionPropertyKey_AverageBitRate, @1000000],
            @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30],
            @[(id)kVTCompressionPropertyKey_ProfileLevel, hevc ? (id)kVTProfileLevel_HEVC_Main_AutoLevel : (id)kVTProfileLevel_H264_High_AutoLevel],
            @[(id)kVTCompressionPropertyKey_ColorPrimaries, (id)kCVImageBufferColorPrimaries_ITU_R_709_2],
            @[(id)kVTCompressionPropertyKey_TransferFunction, (id)kCVImageBufferTransferFunction_ITU_R_709_2],
            @[(id)kVTCompressionPropertyKey_YCbCrMatrix, (id)kCVImageBufferYCbCrMatrix_ITU_R_709_2],
        ];
        OSStatus st; int nf;
        NSMutableDictionary *spec = enc_spec(kind);
        if (lowLatency) spec[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        VTCompressionSessionRef s = open_session(640, 360, codec, spec, nil, props, &c, &st, &nf, false);
        if (!s) { collector_free(&c); return; }
        printf("  encoderID=%s usingHW=%s\n", prop_str(s, kVTCompressionPropertyKey_EncoderID), prop_str(s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder));
        FrameRing ring = ring_make(640, 360, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 16);
        int *out_before_return = calloc(nframes, sizeof(int));
        for (int i = 0; i < nframes; i++) {
            VTEncodeInfoFlags fl = 0;
            OSStatus r = encode_idx(s, ring_at(&ring, i), i, 30, nil, &fl);
            out_before_return[i] = collector_count(&c);
            if (r != noErr) printf("  encode %d -> %s\n", i, vt_err_name(r));
        }
        int before_complete = collector_count(&c);
        OSStatus cs = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        printf("  submitted=%d outputs_before_CompleteFrames=%d outputs_after=%d CompleteFrames=%s\n", nframes, before_complete, collector_count(&c), vt_err_name(cs));
        printf("  outputs seen when EncodeFrame(i) returned:");
        for (int i = 0; i < nframes; i++) printf(" %d", out_before_return[i]);
        printf("\n");
        free(out_before_return);

        CMFormatDescriptionRef firstFd = NULL; int fdChanges = 0; int nalLen = 4;
        bool dts_all_valid = true, dts_monotonic = true, pts_monotonic = true; double lastDts = -1e9, lastPts = -1e9;
        for (int i = 0; i < c.count; i++) {
            OutRec *r = &c.recs[i];
            if (!r->sbuf) { printf("  OUT[%2d] src=%d status=%s flags=%u (no sample buffer)\n", i, r->src_index, vt_err_name(r->status), (unsigned)r->flags); continue; }
            CMFormatDescriptionRef fd = CMSampleBufferGetFormatDescription(r->sbuf);
            if (!firstFd) {
                firstFd = fd; dump_format(fd, hevc);
                size_t cnt; if (hevc) CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fd, 0, NULL, NULL, &cnt, &nalLen); else CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fd, 0, NULL, NULL, &cnt, &nalLen);
            } else if (fd != firstFd) { fdChanges++; if (!CFEqual(fd, firstFd)) printf("  NOTE format description differs (CFEqual false) at output %d\n", i); }
            NSData *bytes = sample_bytes(r->sbuf);
            int types[32], tids[32]; size_t sizes[32]; bool ok;
            int n = walk_nals(bytes.bytes, bytes.length, nalLen, hevc, types, tids, sizes, 32, &ok);
            NSMutableString *nl = [NSMutableString string];
            for (int k = 0; k < n && k < 32; k++) [nl appendFormat:@"%s%d%s(%zu)", k ? "," : "", types[k], hevc ? [[NSString stringWithFormat:@"/tid%d", tids[k]] UTF8String] : [[NSString stringWithFormat:@"/ref%d", tids[k]] UTF8String], sizes[k]];
            if (isnan(r->dts)) dts_all_valid = false;
            if (!isnan(r->dts)) { if (r->dts <= lastDts) dts_monotonic = false; lastDts = r->dts; }
            if (r->pts <= lastPts) pts_monotonic = false; lastPts = r->pts;
            printf("  OUT[%2d] src=%2d pts=%.4f dts=%s dur=%.4f bytes=%6zu NotSync=%d DependsOnOthers=%d IsDependedOnByOthers=%d PartialSync=%d tl=%d nsamples=%ld contiguous=%d nals(len%d %s)=[%s]\n",
                   i, r->src_index, r->pts, isnan(r->dts) ? "INVALID" : [[NSString stringWithFormat:@"%.4f", r->dts] UTF8String], r->dur, r->bytes,
                   r->not_sync, r->depends_on_others, r->depended_on, r->partial_sync, r->temporal_level,
                   (long)CMSampleBufferGetNumSamples(r->sbuf),
                   (int)CMBlockBufferIsRangeContiguous(CMSampleBufferGetDataBuffer(r->sbuf), 0, 0), nalLen, ok ? "tiles-exactly" : "BAD-TILING", nl.UTF8String);
            if (verbose && (i == 0 || i == 1 || i == 2)) {
                CFArrayRef atts = CMSampleBufferGetSampleAttachmentsArray(r->sbuf, false);
                NSString *s1 = atts ? [[[(id)CFArrayGetValueAtIndex(atts, 0) description] componentsSeparatedByCharactersInSet:[NSCharacterSet newlineCharacterSet]] componentsJoinedByString:@" "] : @"(none)";
                while ([s1 containsString:@"  "]) s1 = [s1 stringByReplacingOccurrencesOfString:@"  " withString:@" "];
                printf("     sample attachments: %s\n", s1.UTF8String);
                CFDictionaryRef ba = CMCopyDictionaryOfAttachments(NULL, r->sbuf, kCMAttachmentMode_ShouldPropagate);
                NSString *s2 = ba ? [[[(id)ba description] componentsSeparatedByCharactersInSet:[NSCharacterSet newlineCharacterSet]] componentsJoinedByString:@" "] : @"(none)";
                while ([s2 containsString:@"  "]) s2 = [s2 stringByReplacingOccurrencesOfString:@"  " withString:@" "];
                printf("     buffer attachments: %s\n", s2.UTF8String);
                if (ba) CFRelease(ba);
            }
        }
        printf("  SUMMARY outputs=%d formatDescriptionPointerChanges=%d dts_all_valid=%d dts_strictly_increasing=%d pts_strictly_increasing(output order == display order)=%d\n",
               c.count, fdChanges, dts_all_valid, dts_monotonic, pts_monotonic);
        close_session(s); ring_free(&ring); collector_free(&c);
    }
}

int main(void) {
    run("H264-HW", 'avc1', ENC_HW, true, 16, true, false);
    run("H264-SW", 'avc1', ENC_SW, true, 16, false, false);
    run("HEVC-HW", 'hvc1', ENC_HW, true, 16, true, false);
    run("HEVC-SW", 'hvc1', ENC_SW, true, 16, false, false);
    run("H264-HW", 'avc1', ENC_HW, false, 16, false, false);
    run("HEVC-HW", 'hvc1', ENC_HW, false, 16, false, false);
    run("H264-LL (low-latency spec)", 'avc1', ENC_ANY, false, 16, true, true);
    run("HEVC-LL (low-latency spec)", 'hvc1', ENC_ANY, false, 16, true, true);
    return 0;
}
