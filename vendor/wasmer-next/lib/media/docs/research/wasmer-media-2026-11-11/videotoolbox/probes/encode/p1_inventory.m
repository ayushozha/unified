// Probe 1: encoder inventory.
//  - VTCopyVideoEncoderList full dump
//  - VTCopySupportedPropertyDictionaryForEncoder for H.264/HEVC x hw/sw (+ low-latency spec)
//  - session create attempts for codecs with no listed encoder (AV1, VP9, VP8)
#import "vtcommon.h"

static void dump_supported(const char *label, int w, int h, CMVideoCodecType codec, NSDictionary *spec, bool full) {
    CFStringRef encID = NULL; CFDictionaryRef props = NULL;
    OSStatus st = VTCopySupportedPropertyDictionaryForEncoder(w, h, codec, (CFDictionaryRef)spec, &encID, &props);
    printf("\n== SUPPORTED %s %dx%d codec=%s -> %s encoderID=%s nprops=%ld\n", label, w, h, fcc(codec), vt_err_name(st),
           encID ? [(NSString *)encID UTF8String] : "-", props ? (long)CFDictionaryGetCount(props) : 0);
    if (st != noErr) return;
    NSDictionary *d = (NSDictionary *)props;
    NSArray *keys = [[d allKeys] sortedArrayUsingSelector:@selector(compare:)];
    if (full) {
        for (NSString *k in keys) {
            NSDictionary *v = d[k];
            NSMutableString *line = [NSMutableString stringWithFormat:@"  %@", k];
            id rw = v[(id)kVTPropertyReadWriteStatusKey]; if (rw) [line appendFormat:@" [%@]", rw];
            id ty = v[(id)kVTPropertyTypeKey]; if (ty) [line appendFormat:@" type=%@", ty];
            id mn = v[(id)kVTPropertySupportedValueMinimumKey]; if (mn) [line appendFormat:@" min=%@", mn];
            id mx = v[(id)kVTPropertySupportedValueMaximumKey]; if (mx) [line appendFormat:@" max=%@", mx];
            NSArray *lst = v[(id)kVTPropertySupportedValueListKey];
            if (lst) {
                NSString *s = [[lst valueForKey:@"description"] componentsJoinedByString:@","];
                if (s.length > 400) s = [[s substringToIndex:400] stringByAppendingFormat:@"...(%lu values)", (unsigned long)lst.count];
                [line appendFormat:@" list={%@}", s];
            }
            printf("%s\n", line.UTF8String);
        }
    }
    // Presence matrix line for the keys the WebCodecs mapping needs.
    NSArray *want = @[
        (id)kVTCompressionPropertyKey_AverageBitRate, (id)kVTCompressionPropertyKey_DataRateLimits, (id)kVTCompressionPropertyKey_ConstantBitRate,
        (id)kVTCompressionPropertyKey_VariableBitRate, (id)kVTCompressionPropertyKey_VBVMaxBitRate, (id)kVTCompressionPropertyKey_VBVBufferDuration,
        (id)kVTCompressionPropertyKey_Quality, (id)kVTCompressionPropertyKey_ConstantQualityFactor,
        (id)kVTCompressionPropertyKey_SupportsBaseFrameQP, (id)kVTCompressionPropertyKey_MaxAllowedFrameQP, (id)kVTCompressionPropertyKey_MinAllowedFrameQP,
        (id)kVTCompressionPropertyKey_RealTime, (id)kVTCompressionPropertyKey_ExpectedFrameRate, (id)kVTCompressionPropertyKey_MaximumRealTimeFrameRate,
        (id)kVTCompressionPropertyKey_MaxFrameDelayCount, (id)kVTCompressionPropertyKey_AllowFrameReordering, (id)kVTCompressionPropertyKey_AllowTemporalCompression,
        (id)kVTCompressionPropertyKey_AllowOpenGOP, (id)kVTCompressionPropertyKey_MaxKeyFrameInterval, (id)kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
        (id)kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, (id)kVTCompressionPropertyKey_MaximizePowerEfficiency,
        (id)kVTCompressionPropertyKey_BaseLayerFrameRateFraction, (id)kVTCompressionPropertyKey_BaseLayerBitRateFraction, (id)kVTCompressionPropertyKey_BaseLayerFrameRate,
        (id)kVTCompressionPropertyKey_EnableLTR, (id)kVTCompressionPropertyKey_ReferenceBufferCount,
        (id)kVTCompressionPropertyKey_ProfileLevel, (id)kVTCompressionPropertyKey_H264EntropyMode, (id)kVTCompressionPropertyKey_OutputBitDepth,
        (id)kVTCompressionPropertyKey_ColorPrimaries, (id)kVTCompressionPropertyKey_TransferFunction, (id)kVTCompressionPropertyKey_YCbCrMatrix,
        (id)kVTCompressionPropertyKey_MasteringDisplayColorVolume, (id)kVTCompressionPropertyKey_ContentLightLevelInfo,
        (id)kVTCompressionPropertyKey_HDRMetadataInsertionMode, (id)kVTCompressionPropertyKey_PreserveDynamicHDRMetadata,
        (id)kVTCompressionPropertyKey_AlphaChannelMode, (id)kVTCompressionPropertyKey_TargetQualityForAlpha, (id)kVTCompressionPropertyKey_PreserveAlphaChannel,
        (id)kVTCompressionPropertyKey_MultiPassStorage, (id)kVTCompressionPropertyKey_SuggestedLookAheadFrameCount, (id)kVTCompressionPropertyKey_SpatialAdaptiveQPLevel,
        (id)kVTCompressionPropertyKey_SupportedPresetDictionaries, (id)kVTCompressionPropertyKey_CalculateMeanSquaredError,
        (id)kVTCompressionPropertyKey_MaxH264SliceBytes, (id)kVTCompressionPropertyKey_NumberOfPendingFrames,
        (id)kVTCompressionPropertyKey_PixelBufferPoolIsShared, (id)kVTCompressionPropertyKey_VideoEncoderPixelBufferAttributes,
        (id)kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, (id)kVTCompressionPropertyKey_EncoderID,
        (id)kVTCompressionPropertyKey_EstimatedAverageBytesPerFrame, (id)kVTCompressionPropertyKey_RecommendedParallelizationLimit,
    ];
    printf("  -- MATRIX %s:", label);
    for (NSString *k in want) printf(" %s=%s", [[k stringByReplacingOccurrencesOfString:@"kVTCompressionPropertyKey_" withString:@""] UTF8String], d[k] ? "Y" : "n");
    printf("\n");
    if (encID) CFRelease(encID);
    if (props) CFRelease(props);
}

static void try_create(const char *label, CMVideoCodecType codec, NSDictionary *spec) {
    VTCompressionSessionRef s = NULL;
    OSStatus st = VTCompressionSessionCreate(NULL, 1280, 720, codec, (CFDictionaryRef)spec, NULL, NULL, NULL, NULL, &s);
    printf("CREATE %-28s codec=%s -> %s", label, fcc(codec), vt_err_name(st));
    if (s) {
        printf(" encoderID=%s usingHW=%s", prop_str(s, kVTCompressionPropertyKey_EncoderID), prop_str(s, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder));
        VTCompressionSessionInvalidate(s); CFRelease(s);
    }
    printf("\n");
}

int main(int argc, char **argv) {
    @autoreleasepool {
        bool full = argc > 1 && strcmp(argv[1], "full") == 0;
        CFArrayRef list = NULL;
        OSStatus st = VTCopyVideoEncoderList(NULL, &list);
        printf("VTCopyVideoEncoderList -> %s, %ld entries\n", vt_err_name(st), list ? (long)CFArrayGetCount(list) : 0);
        for (NSDictionary *e in (NSArray *)list) {
            uint32_t codec = [e[(id)kVTVideoEncoderList_CodecType] unsignedIntValue];
            printf("ENC codec=%-4s hw=%-3s id=%-48s name=\"%s\" codecName=\"%s\" instLimit=%s reorder=%s perf=%s qual=%s gpu=%s\n",
                   fcc(codec),
                   [e[(id)kVTVideoEncoderList_IsHardwareAccelerated] boolValue] ? "YES" : "no",
                   [e[(id)kVTVideoEncoderList_EncoderID] UTF8String],
                   [e[(id)kVTVideoEncoderList_EncoderName] UTF8String],
                   [e[(id)kVTVideoEncoderList_CodecName] UTF8String],
                   e[(id)kVTVideoEncoderList_InstanceLimit] ? [[e[(id)kVTVideoEncoderList_InstanceLimit] description] UTF8String] : "-",
                   e[(id)kVTVideoEncoderList_SupportsFrameReordering] ? [[e[(id)kVTVideoEncoderList_SupportsFrameReordering] description] UTF8String] : "-",
                   e[(id)kVTVideoEncoderList_PerformanceRating] ? [[e[(id)kVTVideoEncoderList_PerformanceRating] description] UTF8String] : "-",
                   e[(id)kVTVideoEncoderList_QualityRating] ? [[e[(id)kVTVideoEncoderList_QualityRating] description] UTF8String] : "-",
                   e[(id)kVTVideoEncoderList_GPURegistryID] ? [[e[(id)kVTVideoEncoderList_GPURegistryID] description] UTF8String] : "-");
            NSDictionary *sel = e[(id)kVTVideoEncoderList_SupportedSelectionProperties];
            if (sel) {
                NSString *s = [[[sel description] componentsSeparatedByCharactersInSet:[NSCharacterSet newlineCharacterSet]] componentsJoinedByString:@" "];
                while ([s containsString:@"  "]) s = [s stringByReplacingOccurrencesOfString:@"  " withString:@" "];
                printf("     selection=%s\n", s.UTF8String);
            }
            NSMutableSet *known = [NSMutableSet setWithArray:@[(id)kVTVideoEncoderList_CodecType, (id)kVTVideoEncoderList_EncoderID, (id)kVTVideoEncoderList_CodecName, (id)kVTVideoEncoderList_EncoderName, (id)kVTVideoEncoderList_DisplayName, (id)kVTVideoEncoderList_GPURegistryID, (id)kVTVideoEncoderList_SupportedSelectionProperties, (id)kVTVideoEncoderList_PerformanceRating, (id)kVTVideoEncoderList_QualityRating, (id)kVTVideoEncoderList_InstanceLimit, (id)kVTVideoEncoderList_IsHardwareAccelerated, (id)kVTVideoEncoderList_SupportsFrameReordering]];
            for (NSString *k in e) if (![known containsObject:k]) printf("     extra key %s = %s\n", k.UTF8String, [[e[k] description] UTF8String]);
        }
        // Is any AV1 / VP9 / VP8 encoder listed?
        int av1 = 0, vp9 = 0, vp8 = 0;
        for (NSDictionary *e in (NSArray *)list) {
            uint32_t c = [e[(id)kVTVideoEncoderList_CodecType] unsignedIntValue];
            if (c == 'av01') av1++; if (c == 'vp09') vp9++; if (c == 'vp08') vp8++;
        }
        printf("LISTED av01=%d vp09=%d vp08=%d\n", av1, vp9, vp8);
        if (list) CFRelease(list);

        printf("\n");
        try_create("av01 default", 'av01', nil);
        try_create("av01 require-hw", 'av01', enc_spec(ENC_HW));
        try_create("av01 sw-only", 'av01', enc_spec(ENC_SW));
        try_create("vp09 default", 'vp09', nil);
        try_create("vp08 default", 'vp08', nil);
        try_create("avc1 default", 'avc1', nil);
        try_create("avc1 require-hw", 'avc1', enc_spec(ENC_HW));
        try_create("avc1 sw-only", 'avc1', enc_spec(ENC_SW));
        try_create("hvc1 default", 'hvc1', nil);
        try_create("hvc1 require-hw", 'hvc1', enc_spec(ENC_HW));
        try_create("hvc1 sw-only", 'hvc1', enc_spec(ENC_SW));
        try_create("muxa default", 'muxa', nil);
        try_create("muxa require-hw", 'muxa', enc_spec(ENC_HW));
        try_create("muxa sw-only", 'muxa', enc_spec(ENC_SW));
        NSMutableDictionary *ll = enc_spec(ENC_ANY); ll[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        try_create("avc1 low-latency", 'avc1', ll);
        try_create("hvc1 low-latency", 'hvc1', ll);
        NSMutableDictionary *llsw = enc_spec(ENC_SW); llsw[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        try_create("avc1 low-latency sw-only", 'avc1', llsw);
        try_create("hvc1 low-latency sw-only", 'hvc1', llsw);

        dump_supported("h264-hw", 1920, 1080, 'avc1', enc_spec(ENC_HW), full);
        dump_supported("h264-sw", 1920, 1080, 'avc1', enc_spec(ENC_SW), full);
        dump_supported("hevc-hw", 1920, 1080, 'hvc1', enc_spec(ENC_HW), full);
        dump_supported("hevc-sw", 1920, 1080, 'hvc1', enc_spec(ENC_SW), full);
        dump_supported("h264-lowlatency", 1920, 1080, 'avc1', ll, full);
        dump_supported("hevc-lowlatency", 1920, 1080, 'hvc1', ll, full);
        dump_supported("hevc-alpha-hw", 1920, 1080, 'muxa', enc_spec(ENC_HW), false);
        dump_supported("hevc-alpha-sw", 1920, 1080, 'muxa', enc_spec(ENC_SW), false);
        dump_supported("av01", 1920, 1080, 'av01', nil, false);
    }
    return 0;
}
