// p4_frameproc: VTFrameProcessor and its seven processors on this machine.
//  - isSupported / limits / pixel formats / reference-frame counts, without starting anything
//  - model status for the super-resolution scaler (query only; this probe NEVER requests a model download)
//  - session start cost and per-frame cost for the processors that start without a download
//
// WARNING, observed on 2026-11-11: the first run of this probe printed configurationModelStatus=DownloadRequired
// for VTSuperResolutionScaler; eight minutes later a second run printed Ready, although nothing here calls
// downloadConfigurationModelWithCompletionHandler. Touching these classes very likely made the OS fetch the model
// in the background. Section [7] therefore only instantiates the configuration when VT_PROBE_TOUCH_SUPERRES=1 is set.
#import "vt_common.h"
#import <VideoToolbox/VTFrameProcessor.h>
#import <VideoToolbox/VTFrameProcessor_SuperResolutionScaler.h>
#import <VideoToolbox/VTFrameProcessor_LowLatencySuperResolutionScaler.h>
#import <VideoToolbox/VTFrameProcessor_LowLatencyFrameInterpolation.h>
#import <mach/mach.h>

static VTPixelTransferSessionRef gXfer;

static double rss_mb(void) {
    mach_task_basic_info_data_t info; mach_msg_type_number_t n = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &n) != KERN_SUCCESS) return 0;
    return (double)info.resident_size / 1048576.0;
}

static NSString *fmts(NSArray<NSNumber *> *a) {
    NSMutableArray *o = [NSMutableArray array]; char c[5];
    for (NSNumber *n in a) [o addObject:@(fcc(n.unsignedIntValue, c))];
    return [o componentsJoinedByString:@","];
}

// A buffer that satisfies the processor's attribute dictionary, filled from a synthetic NV12 frame.
static CVPixelBufferRef buffer_for(NSDictionary *attrs, int w, int h, int idx, BOOL fill) {
    NSMutableDictionary *a = [attrs mutableCopy] ?: [NSMutableDictionary dictionary];
    id pf = a[(id)kCVPixelBufferPixelFormatTypeKey];
    OSType f = [pf isKindOfClass:[NSArray class]] ? [[pf firstObject] unsignedIntValue] : (pf ? [pf unsignedIntValue] : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    if (!a[(id)kCVPixelBufferIOSurfacePropertiesKey]) a[(id)kCVPixelBufferIOSurfacePropertiesKey] = @{};
    if (a[(id)kCVPixelBufferWidthKey]) w = [a[(id)kCVPixelBufferWidthKey] intValue];
    if (a[(id)kCVPixelBufferHeightKey]) h = [a[(id)kCVPixelBufferHeightKey] intValue];
    CVPixelBufferRef pb = NULL;
    CVReturn r = CVPixelBufferCreate(NULL, w, h, f, (__bridge CFDictionaryRef)a, &pb);
    if (r != kCVReturnSuccess) { char c[5]; printf("    (CVPixelBufferCreate %dx%d '%s' -> %d)\n", w, h, fcc(f, c), r); return NULL; }
    if (fill) {
        CVPixelBufferRef src = make_frame(w, h, idx, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        CVBufferSetAttachment(src, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
        OSStatus st = VTPixelTransferSessionTransferImage(gXfer, src, pb);
        if (st != noErr) printf("    (fill transfer -> %d)\n", (int)st);
        CVPixelBufferRelease(src);
    }
    return pb;
}

static void describe(id<VTFrameProcessorConfiguration> cfg, const char *name) {
    if (!cfg) { printf("    %s: configuration init returned nil\n", name); return; }
    NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
    printf("    %s: source formats [%s]\n", name, fmts(cfg.frameSupportedPixelFormats).UTF8String);
    printf("    source attrs keys: %s\n", [[[sa.allKeys sortedArrayUsingSelector:@selector(compare:)] componentsJoinedByString:@","] UTF8String]);
    id dpf = da[(id)kCVPixelBufferPixelFormatTypeKey];
    printf("    destination attrs: %dx%d formats [%s] keys: %s\n", [da[(id)kCVPixelBufferWidthKey] intValue], [da[(id)kCVPixelBufferHeightKey] intValue],
           [dpf isKindOfClass:[NSArray class]] ? fmts(dpf).UTF8String : (dpf ? fmts(@[dpf]).UTF8String : "-"),
           [[[da.allKeys sortedArrayUsingSelector:@selector(compare:)] componentsJoinedByString:@","] UTF8String]);
    if ([(id)cfg respondsToSelector:@selector(previousFrameCount)]) printf("    previousFrameCount=%ld", (long)[(id)cfg previousFrameCount]);
    if ([(id)cfg respondsToSelector:@selector(nextFrameCount)]) printf(" nextFrameCount=%ld", (long)[(id)cfg nextFrameCount]);
    printf("\n");
}

static void class_limits(Class c) {
    if ([c respondsToSelector:@selector(maximumDimensions)]) { CMVideoDimensions d = [c maximumDimensions]; printf("    maximumDimensions=%dx%d", d.width, d.height); }
    if ([c respondsToSelector:@selector(minimumDimensions)]) { CMVideoDimensions d = [c minimumDimensions]; printf(" minimumDimensions=%dx%d", d.width, d.height); }
    if ([c respondsToSelector:@selector(supportedScaleFactors)]) printf(" supportedScaleFactors=[%s]", [[[c supportedScaleFactors] componentsJoinedByString:@","] UTF8String]);
    if ([c respondsToSelector:@selector(supportedRevisions)]) printf(" supportedRevisions=%s", [[[c supportedRevisions] description] UTF8String]);
    printf("\n");
}

// Runs `frames` process calls built by `make`; prints start and per-frame cost.
static void run(const char *name, id<VTFrameProcessorConfiguration> cfg, int frames, id<VTFrameProcessorParameters> (^make)(int i)) {
    if (!cfg) return;
    VTFrameProcessor *p = [[VTFrameProcessor alloc] init];
    NSError *err = nil;
    double rss0 = rss_mb(), t0 = now_ms();
    BOOL ok = [p startSessionWithConfiguration:cfg error:&err];
    double tStart = now_ms() - t0;
    printf("    %s: startSession -> %s in %.1f ms%s%s\n", name, ok ? "OK" : "FAILED", tStart, err ? "  error: " : "", err ? [[NSString stringWithFormat:@"%@ %ld", err.domain, (long)err.code] UTF8String] : "");
    if (!ok) return;
    double first = 0, total = 0; int done = 0;
    for (int i = 0; i < frames; i++) {
        @autoreleasepool {
            id<VTFrameProcessorParameters> prm = make(i);
            if (!prm) { printf("    %s: parameters init returned nil at frame %d\n", name, i); break; }
            err = nil; t0 = now_ms();
            ok = [p processWithParameters:prm error:&err];
            double dt = now_ms() - t0;
            if (!ok) { printf("    %s: process frame %d FAILED: %s %ld\n", name, i, err.domain.UTF8String, (long)err.code); break; }
            if (i == 0) first = dt; else total += dt;
            done++;
        }
    }
    [p endSession];
    if (done) printf("    %s: %d frames processed; first %.1f ms, steady %.2f ms/frame; process RSS %.0f -> %.0f MB\n", name, done, first, done > 1 ? total / (done - 1) : 0, rss0, rss_mb());
}

int main(void) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IOLBF, 0);
        printf("p4_frameproc: macOS %s\n", [[[NSProcessInfo processInfo] operatingSystemVersionString] UTF8String]);
        VTPixelTransferSessionCreate(NULL, &gXfer);

        // ---- 1. VTLowLatencySuperResolutionScaler ----
        printf("\n[1] VTLowLatencySuperResolutionScaler: isSupported=%d\n", [VTLowLatencySuperResolutionScalerConfiguration isSupported]);
        class_limits([VTLowLatencySuperResolutionScalerConfiguration class]);
        int probeDims[][2] = { {640, 360}, {960, 540}, {1280, 720}, {1920, 1080}, {3840, 2160} };
        for (int i = 0; i < 5; i++)
            printf("    supportedScaleFactorsForFrameWidth:%d frameHeight:%d = [%s]\n", probeDims[i][0], probeDims[i][1],
                   [[[VTLowLatencySuperResolutionScalerConfiguration supportedScaleFactorsForFrameWidth:probeDims[i][0] frameHeight:probeDims[i][1]] componentsJoinedByString:@","] UTF8String]);
        if ([VTLowLatencySuperResolutionScalerConfiguration isSupported]) {
            NSArray *sf = [VTLowLatencySuperResolutionScalerConfiguration supportedScaleFactorsForFrameWidth:960 frameHeight:540];
            if (sf.count) {
                float factor = [sf containsObject:@2] ? 2.0f : [sf.firstObject floatValue];
                VTLowLatencySuperResolutionScalerConfiguration *cfg = [[VTLowLatencySuperResolutionScalerConfiguration alloc] initWithFrameWidth:960 frameHeight:540 scaleFactor:factor];
                describe(cfg, "960x540");
                NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
                char label[64]; snprintf(label, sizeof label, "960x540 x%.1f", factor);
                run(label, cfg, 20, ^id<VTFrameProcessorParameters>(int i) {
                    CVPixelBufferRef s = buffer_for(sa, 960, 540, i, YES), d = buffer_for(da, (int)(960 * factor), (int)(540 * factor), 0, NO);
                    if (!s || !d) return nil;
                    VTFrameProcessorFrame *sf_ = [[VTFrameProcessorFrame alloc] initWithBuffer:s presentationTimeStamp:CMTimeMake(i * 1001, 30000)];
                    VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake(i * 1001, 30000)];
                    CVPixelBufferRelease(s); CVPixelBufferRelease(d);
                    return [[VTLowLatencySuperResolutionScalerParameters alloc] initWithSourceFrame:sf_ destinationFrame:df];
                });
            }
        }

        // ---- 2. VTLowLatencyFrameInterpolation ----
        printf("\n[2] VTLowLatencyFrameInterpolation: isSupported=%d\n", [VTLowLatencyFrameInterpolationConfiguration isSupported]);
        if ([VTLowLatencyFrameInterpolationConfiguration isSupported]) {
            printf("    maximumDimensionForSpatialScaleFactor:1 = %ld, maximumPixelCountForSpatialScaleFactor:1 = %ld; for factor 2: %ld, %ld\n",
                   (long)[VTLowLatencyFrameInterpolationConfiguration maximumDimensionForSpatialScaleFactor:1], (long)[VTLowLatencyFrameInterpolationConfiguration maximumPixelCountForSpatialScaleFactor:1],
                   (long)[VTLowLatencyFrameInterpolationConfiguration maximumDimensionForSpatialScaleFactor:2], (long)[VTLowLatencyFrameInterpolationConfiguration maximumPixelCountForSpatialScaleFactor:2]);
            VTLowLatencyFrameInterpolationConfiguration *cfg = [[VTLowLatencyFrameInterpolationConfiguration alloc] initWithFrameWidth:1280 frameHeight:720 numberOfInterpolatedFrames:1];
            describe(cfg, "1280x720 x1 frame");
            NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
            __block VTFrameProcessorFrame *prev = nil;
            run("1280x720, 1 interpolated frame", cfg, 12, ^id<VTFrameProcessorParameters>(int i) {
                CVPixelBufferRef s = buffer_for(sa, 1280, 720, i + 1, YES), d = buffer_for(da, 1280, 720, 0, NO);
                if (!s || !d) return nil;
                if (!prev) { CVPixelBufferRef p0 = buffer_for(sa, 1280, 720, 0, YES); prev = [[VTFrameProcessorFrame alloc] initWithBuffer:p0 presentationTimeStamp:CMTimeMake(0, 30000)]; CVPixelBufferRelease(p0); }
                VTFrameProcessorFrame *cur = [[VTFrameProcessorFrame alloc] initWithBuffer:s presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake((i + 1) * 1001 - 500, 30000)];
                CVPixelBufferRelease(s); CVPixelBufferRelease(d);
                id prm = [[VTLowLatencyFrameInterpolationParameters alloc] initWithSourceFrame:cur previousFrame:prev interpolationPhase:@[@0.5f] destinationFrames:@[df]];
                prev = cur;
                return prm;
            });
        }

        // ---- 3. VTTemporalNoiseFilter ----
        printf("\n[3] VTTemporalNoiseFilter: isSupported=%d\n", [VTTemporalNoiseFilterConfiguration isSupported]);
        class_limits([VTTemporalNoiseFilterConfiguration class]);
        printf("    supportedSourcePixelFormats=[%s]\n", fmts([VTTemporalNoiseFilterConfiguration supportedSourcePixelFormats]).UTF8String);
        if ([VTTemporalNoiseFilterConfiguration isSupported]) {
            VTTemporalNoiseFilterConfiguration *cfg = [[VTTemporalNoiseFilterConfiguration alloc] initWithFrameWidth:1920 frameHeight:1080 sourcePixelFormat:kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange];
            describe(cfg, "1920x1080 420v");
            NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
            NSMutableArray<VTFrameProcessorFrame *> *history = [NSMutableArray array];
            NSInteger maxPrev = cfg ? cfg.previousFrameCount : 0;
            run("1920x1080, past references only", cfg, 12, ^id<VTFrameProcessorParameters>(int i) {
                CVPixelBufferRef s = buffer_for(sa, 1920, 1080, i + 1, YES), d = buffer_for(da, 1920, 1080, 0, NO);
                if (!s || !d) return nil;
                if (!history.count) { CVPixelBufferRef p0 = buffer_for(sa, 1920, 1080, 0, YES); [history addObject:[[VTFrameProcessorFrame alloc] initWithBuffer:p0 presentationTimeStamp:CMTimeMake(0, 30000)]]; CVPixelBufferRelease(p0); }
                VTFrameProcessorFrame *cur = [[VTFrameProcessorFrame alloc] initWithBuffer:s presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                CVPixelBufferRelease(s); CVPixelBufferRelease(d);
                id prm = [[VTTemporalNoiseFilterParameters alloc] initWithSourceFrame:cur nextFrames:@[] previousFrames:[history copy] destinationFrame:df filterStrength:0.5f hasDiscontinuity:(i == 0)];
                [history addObject:cur];
                while ((NSInteger)history.count > MAX(maxPrev, 1)) [history removeObjectAtIndex:0];
                return prm;
            });
        }

        // ---- 4. VTFrameRateConversion ----
        printf("\n[4] VTFrameRateConversion: isSupported=%d\n", [VTFrameRateConversionConfiguration isSupported]);
        class_limits([VTFrameRateConversionConfiguration class]);
        if ([VTFrameRateConversionConfiguration isSupported]) {
            VTFrameRateConversionConfiguration *cfg = [[VTFrameRateConversionConfiguration alloc] initWithFrameWidth:1280 frameHeight:720 usePrecomputedFlow:NO
                qualityPrioritization:VTFrameRateConversionConfigurationQualityPrioritizationNormal revision:[VTFrameRateConversionConfiguration defaultRevision]];
            describe(cfg, "1280x720 normal");
            NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
            __block VTFrameProcessorFrame *cur = nil;
            run("1280x720, 1 interpolated frame", cfg, 8, ^id<VTFrameProcessorParameters>(int i) {
                if (!cur) { CVPixelBufferRef p0 = buffer_for(sa, 1280, 720, 0, YES); cur = [[VTFrameProcessorFrame alloc] initWithBuffer:p0 presentationTimeStamp:CMTimeMake(0, 30000)]; CVPixelBufferRelease(p0); }
                CVPixelBufferRef n = buffer_for(sa, 1280, 720, i + 1, YES), d = buffer_for(da, 1280, 720, 0, NO);
                if (!n || !d) return nil;
                VTFrameProcessorFrame *nf = [[VTFrameProcessorFrame alloc] initWithBuffer:n presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake(i * 1001 + 500, 30000)];
                CVPixelBufferRelease(n); CVPixelBufferRelease(d);
                id prm = [[VTFrameRateConversionParameters alloc] initWithSourceFrame:cur nextFrame:nf opticalFlow:nil interpolationPhase:@[@0.5f]
                    submissionMode:(i == 0 ? VTFrameRateConversionParametersSubmissionModeRandom : VTFrameRateConversionParametersSubmissionModeSequential) destinationFrames:@[df]];
                cur = nf;
                return prm;
            });
        }

        // ---- 5. VTOpticalFlow ----
        printf("\n[5] VTOpticalFlow: isSupported=%d\n", [VTOpticalFlowConfiguration isSupported]);
        class_limits([VTOpticalFlowConfiguration class]);
        if ([VTOpticalFlowConfiguration isSupported]) {
            VTOpticalFlowConfiguration *cfg = [[VTOpticalFlowConfiguration alloc] initWithFrameWidth:1280 frameHeight:720
                qualityPrioritization:VTOpticalFlowConfigurationQualityPrioritizationNormal revision:[VTOpticalFlowConfiguration defaultRevision]];
            describe(cfg, "1280x720 normal");
            NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
            __block VTFrameProcessorFrame *cur = nil;
            run("1280x720 flow", cfg, 8, ^id<VTFrameProcessorParameters>(int i) {
                if (!cur) { CVPixelBufferRef p0 = buffer_for(sa, 1280, 720, 0, YES); cur = [[VTFrameProcessorFrame alloc] initWithBuffer:p0 presentationTimeStamp:CMTimeMake(0, 30000)]; CVPixelBufferRelease(p0); }
                CVPixelBufferRef n = buffer_for(sa, 1280, 720, i + 1, YES), f1 = buffer_for(da, 1280, 720, 0, NO), f2 = buffer_for(da, 1280, 720, 0, NO);
                if (!n || !f1 || !f2) return nil;
                VTFrameProcessorFrame *nf = [[VTFrameProcessorFrame alloc] initWithBuffer:n presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                VTFrameProcessorOpticalFlow *flow = [[VTFrameProcessorOpticalFlow alloc] initWithForwardFlow:f1 backwardFlow:f2];
                CVPixelBufferRelease(n); CVPixelBufferRelease(f1); CVPixelBufferRelease(f2);
                id prm = [[VTOpticalFlowParameters alloc] initWithSourceFrame:cur nextFrame:nf
                    submissionMode:(i == 0 ? VTOpticalFlowParametersSubmissionModeRandom : VTOpticalFlowParametersSubmissionModeSequential) destinationOpticalFlow:flow];
                cur = nf;
                return prm;
            });
        }

        // ---- 6. VTMotionBlur ----
        printf("\n[6] VTMotionBlur: isSupported=%d\n", [VTMotionBlurConfiguration isSupported]);
        class_limits([VTMotionBlurConfiguration class]);
        if ([VTMotionBlurConfiguration isSupported]) {
            VTMotionBlurConfiguration *cfg = [[VTMotionBlurConfiguration alloc] initWithFrameWidth:1280 frameHeight:720 usePrecomputedFlow:NO
                qualityPrioritization:VTMotionBlurConfigurationQualityPrioritizationNormal revision:[VTMotionBlurConfiguration defaultRevision]];
            describe(cfg, "1280x720 normal");
            NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
            __block VTFrameProcessorFrame *prev = nil, *cur = nil;
            run("1280x720 strength 50", cfg, 6, ^id<VTFrameProcessorParameters>(int i) {
                if (!cur) { CVPixelBufferRef p0 = buffer_for(sa, 1280, 720, 0, YES); cur = [[VTFrameProcessorFrame alloc] initWithBuffer:p0 presentationTimeStamp:CMTimeMake(0, 30000)]; CVPixelBufferRelease(p0); }
                CVPixelBufferRef n = buffer_for(sa, 1280, 720, i + 1, YES), d = buffer_for(da, 1280, 720, 0, NO);
                if (!n || !d) return nil;
                VTFrameProcessorFrame *nf = [[VTFrameProcessorFrame alloc] initWithBuffer:n presentationTimeStamp:CMTimeMake((i + 1) * 1001, 30000)];
                VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake(i * 1001, 30000)];
                CVPixelBufferRelease(n); CVPixelBufferRelease(d);
                id prm = [[VTMotionBlurParameters alloc] initWithSourceFrame:cur nextFrame:nf previousFrame:prev nextOpticalFlow:nil previousOpticalFlow:nil motionBlurStrength:50
                    submissionMode:(i == 0 ? VTMotionBlurParametersSubmissionModeRandom : VTMotionBlurParametersSubmissionModeSequential) destinationFrame:df];
                prev = cur; cur = nf;
                return prm;
            });
        }

        // ---- 7. VTSuperResolutionScaler (may need a model download: query only) ----
        printf("\n[7] VTSuperResolutionScaler: isSupported=%d\n", [VTSuperResolutionScalerConfiguration isSupported]);
        class_limits([VTSuperResolutionScalerConfiguration class]);
        if (!getenv("VT_PROBE_TOUCH_SUPERRES")) {
            printf("    configuration not instantiated (set VT_PROBE_TOUCH_SUPERRES=1 to query the model status and, if the model is present, time a session)\n");
        } else if ([VTSuperResolutionScalerConfiguration isSupported]) {
            NSArray *sf = [VTSuperResolutionScalerConfiguration supportedScaleFactors];
            NSInteger factor = sf.count ? [sf.firstObject integerValue] : 2;
            VTSuperResolutionScalerConfiguration *cfg = [[VTSuperResolutionScalerConfiguration alloc] initWithFrameWidth:960 frameHeight:540 scaleFactor:factor
                inputType:VTSuperResolutionScalerConfigurationInputTypeVideo usePrecomputedFlow:NO
                qualityPrioritization:VTSuperResolutionScalerConfigurationQualityPrioritizationNormal revision:[VTSuperResolutionScalerConfiguration defaultRevision]];
            describe(cfg, "960x540 video");
            if (cfg) {
                const char *names[] = { "DownloadRequired", "Downloading", "Ready" };
                NSInteger ms = cfg.configurationModelStatus;
                printf("    configurationModelStatus=%ld (%s), configurationModelPercentageAvailable=%.2f\n", (long)ms, ms >= 0 && ms <= 2 ? names[ms] : "?", cfg.configurationModelPercentageAvailable);
                if (ms != VTSuperResolutionScalerConfigurationModelStatusReady) {
                    printf("    model not present: NOT starting a session and NOT requesting a download (probe rule). Cost untested.\n");
                } else {
                    NSDictionary *sa = cfg.sourcePixelBufferAttributes, *da = cfg.destinationPixelBufferAttributes;
                    __block VTFrameProcessorFrame *prev = nil, *prevOut = nil;
                    run("960x540 video", cfg, 6, ^id<VTFrameProcessorParameters>(int i) {
                        CVPixelBufferRef s = buffer_for(sa, 960, 540, i, YES), d = buffer_for(da, (int)(960 * factor), (int)(540 * factor), 0, NO);
                        if (!s || !d) return nil;
                        VTFrameProcessorFrame *cur = [[VTFrameProcessorFrame alloc] initWithBuffer:s presentationTimeStamp:CMTimeMake(i * 1001, 30000)];
                        VTFrameProcessorFrame *df = [[VTFrameProcessorFrame alloc] initWithBuffer:d presentationTimeStamp:CMTimeMake(i * 1001, 30000)];
                        CVPixelBufferRelease(s); CVPixelBufferRelease(d);
                        id prm = [[VTSuperResolutionScalerParameters alloc] initWithSourceFrame:cur previousFrame:prev previousOutputFrame:prevOut opticalFlow:nil
                            submissionMode:(i == 0 ? VTSuperResolutionScalerParametersSubmissionModeRandom : VTSuperResolutionScalerParametersSubmissionModeSequential) destinationFrame:df];
                        prev = cur; prevOut = df;
                        return prm;
                    });
                }
            }
        }

        // ---- VTMotionEstimationSession (C API, macOS 26) ----
        printf("\n[8] VTMotionEstimationSession\n");
        {
            VTMotionEstimationSessionRef me = NULL;
            OSStatus st = VTMotionEstimationSessionCreate(NULL, NULL, 1280, 720, &me);
            printf("    create(1280x720) -> %d\n", (int)st);
            if (me) {
                CFDictionaryRef a = NULL;
                st = VTMotionEstimationSessionCopySourcePixelBufferAttributes(me, &a);
                NSDictionary *na = CFBridgingRelease(a);
                id pf = na[(id)kCVPixelBufferPixelFormatTypeKey];
                printf("    source attributes -> %d formats [%s]\n", (int)st, [pf isKindOfClass:[NSArray class]] ? fmts(pf).UTF8String : (pf ? fmts(@[pf]).UTF8String : "-"));
                CVPixelBufferRef a0 = make_frame(1280, 720, 0, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), a1 = make_frame(1280, 720, 1, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
                __block double t1 = 0; double t0 = now_ms();
                st = VTMotionEstimationSessionEstimateMotionVectors(me, a0, a1, 0, NULL, ^(OSStatus s2, VTMotionEstimationInfoFlags f, CFDictionaryRef info, CVPixelBufferRef mv) {
                    t1 = now_ms(); char c[5];
                    if (mv) printf("    output: status=%d motion-vector buffer %zux%zu '%s'\n", (int)s2, CVPixelBufferGetWidth(mv), CVPixelBufferGetHeight(mv), fcc(CVPixelBufferGetPixelFormatType(mv), c));
                    else printf("    output: status=%d (no buffer)\n", (int)s2);
                });
                OSStatus cs = VTMotionEstimationSessionCompleteFrames(me);
                printf("    EstimateMotionVectors -> %d, CompleteFrames -> %d, first call %.1f ms\n", (int)st, (int)cs, t1 ? t1 - t0 : -1.0);
                CVPixelBufferRelease(a0); CVPixelBufferRelease(a1);
                VTMotionEstimationSessionInvalidate(me); CFRelease(me);
            }
        }

        // ---- VTHDRPerFrameMetadataGenerationSession (C API, macOS 15) ----
        printf("\n[9] VTHDRPerFrameMetadataGenerationSession\n");
        {
            VTHDRPerFrameMetadataGenerationSessionRef hs = NULL;
            OSStatus st = VTHDRPerFrameMetadataGenerationSessionCreate(NULL, 30.0f, NULL, &hs);
            printf("    create(30 fps, options NULL) -> %d\n", (int)st);
            if (hs) {
                CVPixelBufferRef pb = make_frame(1920, 1080, 0, kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange);
                CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
                CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_2100_HLG, kCVAttachmentMode_ShouldPropagate);
                CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
                CFDictionaryRef before = CVBufferCopyAttachments(pb, kCVAttachmentMode_ShouldPropagate);
                double t0 = now_ms();
                st = VTHDRPerFrameMetadataGenerationSessionAttachMetadata(hs, pb, false);
                double dt = now_ms() - t0;
                CFDictionaryRef after = CVBufferCopyAttachments(pb, kCVAttachmentMode_ShouldPropagate);
                NSMutableArray *added = [NSMutableArray array];
                for (NSString *k in (__bridge NSDictionary *)after) if (!((__bridge NSDictionary *)before)[k]) [added addObject:k];
                printf("    AttachMetadata(1080p x420 HLG) -> %d in %.2f ms; attachments added: %s\n", (int)st, dt, [[added componentsJoinedByString:@","] UTF8String]);
                if (before) CFRelease(before);
                if (after) CFRelease(after);
                CVPixelBufferRelease(pb); CFRelease(hs);
            }
        }
    }
    return 0;
}
