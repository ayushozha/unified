// p9_present.m - the Apple "presentation tier" driven headless (no window, no layer on screen).
//   p9_present pb renderer        decoded IOSurface NV12 pixel buffers -> AVSampleBufferVideoRenderer + synchronizer
//   p9_present pb layer           same, through an AVSampleBufferDisplayLayer that is in no layer tree
//   p9_present h264 FILE renderer compressed H.264 samples from a fragmented MP4 -> AVSampleBufferVideoRenderer
//   p9_present h264 FILE layer    same, through an unattached AVSampleBufferDisplayLayer
//   ... window-off | window-on   instead of "layer": the layer sits in a borderless click-through window ordered behind
//                                 everything, either far off-screen or as a 64x48 px patch in the bottom-left screen corner
//   append "force" to a video mode to enqueue 90 samples even though readyForMoreMediaData is NO
//   p9_present audio              AVSampleBufferAudioRenderer (muted, volume 0, fed digital silence) + synchronizer:
//                                 which clock drives the timebase, how much audio it accepts, start-up delay
// Nothing is drawn on screen and no sound is produced.
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <mach/mach_time.h>
#include "fmp4.h"

static mach_timebase_info_data_t tbi;
static double now_s(void) { return (double)mach_absolute_time() * tbi.numer / tbi.denom / 1e9; }
static double g_t0; static int g_force;
static void spin(double seconds) { CFRunLoopRunInMode(kCFRunLoopDefaultMode, seconds, false); }
#define LOG(...) do { printf("[%7.3f] ", now_s() - g_t0); printf(__VA_ARGS__); printf("\n"); fflush(stdout); } while (0)

static const char *fourcc(OSType v) { static char b[8]; b[0] = (char)(v >> 24); b[1] = (char)(v >> 16); b[2] = (char)(v >> 8); b[3] = (char)v; b[4] = 0; return b; }

static void describe_source(const char *label, CMTimebaseRef tb) {
    CMClockOrTimebaseRef src = CMTimebaseCopySource(tb); CMClockRef ult = CMTimebaseCopyUltimateSourceClock(tb); CMClockRef host = CMClockGetHostTimeClock();
    CFStringRef d = ult ? CFCopyDescription(ult) : NULL; char buf[400] = ""; if (d) { CFStringGetCString(d, buf, sizeof buf, kCFStringEncodingUTF8); CFRelease(d); }
    LOG("%s: source is %s; ultimate source clock %s host time clock; relative rate to host=%.9f; rate=%.2f time=%.4f; clock: %.200s", label,
        src && CFGetTypeID(src) == CMClockGetTypeID() ? "a CMClock" : "a CMTimebase", ult == host ? "IS the" : "is NOT the", CMSyncGetRelativeRate(tb, host), CMTimebaseGetRate(tb), CMTimeGetSeconds(CMTimebaseGetTime(tb)), buf);
    if (src) CFRelease(src); if (ult) CFRelease(ult);
}

// ---------- sample sources
static CMSampleBufferRef make_pb_sample(int index, int fps, CVPixelBufferRef *outPB) {
    NSDictionary *attrs = @{(id)kCVPixelBufferIOSurfacePropertiesKey: @{}, (id)kCVPixelBufferMetalCompatibilityKey: @YES};
    CVPixelBufferRef pb = NULL; CVPixelBufferCreate(NULL, 320, 240, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, (__bridge CFDictionaryRef)attrs, &pb);
    CVPixelBufferLockBaseAddress(pb, 0);
    uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(pb, 0); size_t stride = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
    for (int r = 0; r < 240; r++) memset(y + r * stride, 16 + (index % 200), 320);
    y[0] = (uint8_t)(index & 0xff); y[1] = (uint8_t)(index >> 8); // frame id readable from the displayed buffer
    uint8_t *uv = CVPixelBufferGetBaseAddressOfPlane(pb, 1); memset(uv, 128, CVPixelBufferGetBytesPerRowOfPlane(pb, 1) * 120);
    CVPixelBufferUnlockBaseAddress(pb, 0);
    CMVideoFormatDescriptionRef fd = NULL; CMVideoFormatDescriptionCreateForImageBuffer(NULL, pb, &fd);
    CMSampleTimingInfo ti = {CMTimeMake(1, fps), CMTimeMake(index, fps), kCMTimeInvalid};
    CMSampleBufferRef sb = NULL; CMSampleBufferCreateReadyWithImageBuffer(NULL, pb, fd, &ti, &sb);
    CFRelease(fd); if (outPB) *outPB = pb; else CFRelease(pb);
    return sb;
}

typedef struct { Fmp4 f; CMVideoFormatDescriptionRef fd; int nalLen; } H264Src;
static int h264_open(H264Src *s, const char *path) {
    if (fmp4_open(&s->f, path) || !s->f.avcc) return -1;
    const uint8_t *a = s->f.avcc; s->nalLen = (a[4] & 3) + 1; int nsps = a[5] & 0x1f; const uint8_t *p = a + 6;
    const uint8_t *ps[8]; size_t pl[8]; int n = 0;
    for (int i = 0; i < nsps && n < 8; i++) { size_t l = rd16(p); ps[n] = p + 2; pl[n++] = l; p += 2 + l; }
    int npps = *p++; for (int i = 0; i < npps && n < 8; i++) { size_t l = rd16(p); ps[n] = p + 2; pl[n++] = l; p += 2 + l; }
    OSStatus st = CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, (size_t)n, ps, pl, s->nalLen, &s->fd);
    return st ? -1 : 0;
}
static CMSampleBufferRef h264_sample(H264Src *s, size_t i) {
    Fmp4Sample *m = &s->f.samples[i]; CMBlockBufferRef bb = NULL;
    CMBlockBufferCreateWithMemoryBlock(NULL, NULL, m->size, NULL, NULL, 0, m->size, kCMBlockBufferAssureMemoryNowFlag, &bb);
    CMBlockBufferReplaceDataBytes(s->f.data + m->offset, bb, 0, m->size);
    CMSampleTimingInfo ti = {CMTimeMake(m->duration, (int32_t)s->f.timescale), CMTimeMake((int64_t)m->dts + m->cts, (int32_t)s->f.timescale), CMTimeMake((int64_t)m->dts, (int32_t)s->f.timescale)};
    size_t sz = m->size; CMSampleBufferRef sb = NULL; CMSampleBufferCreateReady(NULL, bb, s->fd, 1, 1, &ti, 1, &sz, &sb); CFRelease(bb);
    if (m->flags & 0x00010000) { CFArrayRef arr = CMSampleBufferGetSampleAttachmentsArray(sb, true); CFMutableDictionaryRef d = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(arr, 0); CFDictionarySetValue(d, kCMSampleAttachmentKey_NotSync, kCFBooleanTrue); }
    return sb;
}

static void report_displayed(AVSampleBufferVideoRenderer *r, const char *when, CVPixelBufferRef *enqueued, int nEnq) {
    CVPixelBufferRef pb = [r copyDisplayedPixelBuffer];
    if (!pb) { LOG("copyDisplayedPixelBuffer (%s) = NULL", when); return; }
    OSType fmt = CVPixelBufferGetPixelFormatType(pb); int same = -1; for (int i = 0; i < nEnq; i++) if (enqueued && enqueued[i] == pb) same = i;
    IOSurfaceRef surf = CVPixelBufferGetIOSurface(pb); int sameSurface = -1; for (int i = 0; i < nEnq && surf; i++) if (enqueued && enqueued[i] && CVPixelBufferGetIOSurface(enqueued[i]) && IOSurfaceGetID(CVPixelBufferGetIOSurface(enqueued[i])) == IOSurfaceGetID(surf)) sameSurface = i;
    int idx = -1; if (CVPixelBufferIsPlanar(pb) && (fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange || fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)) { CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly); uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(pb, 0); idx = y[0] | (y[1] << 8); CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly); }
    LOG("copyDisplayedPixelBuffer (%s) = %p: %zux%zu '%s' IOSurface=%s ; first two luma bytes decode to frame id %d ; same CVPixelBuffer object as enqueued frame %d ; same IOSurfaceID as enqueued frame %d (-1 = none)", when, (void *)pb,
        CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), fourcc(fmt), surf ? "yes" : "no", idx, same, sameSurface);
    CFRelease(pb);
}

static int run_video(int compressed, const char *path, int useLayer) {
    AVSampleBufferDisplayLayer *layer = nil; AVSampleBufferVideoRenderer *r = nil;
    NSWindow *win = nil;
    if (useLayer) { layer = [AVSampleBufferDisplayLayer layer]; layer.frame = CGRectMake(0, 0, 320, 240); r = layer.sampleBufferRenderer;
        if (useLayer >= 2) { // host the layer in a borderless, click-through window ordered BEHIND everything; mode 2 = positioned far off every screen, mode 3 = 64x48 px in the bottom-left corner of the main screen
            [NSApplication sharedApplication]; [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
            NSRect fr = useLayer == 2 ? NSMakeRect(-20000, -20000, 320, 240) : NSMakeRect(0, 0, 64, 48);
            win = [[NSWindow alloc] initWithContentRect:fr styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO]; win.releasedWhenClosed = NO; win.ignoresMouseEvents = YES;
            win.contentView.wantsLayer = YES; layer.frame = win.contentView.bounds; [win.contentView.layer addSublayer:layer]; [win orderBack:nil]; [CATransaction flush]; spin(0.2);
            LOG("layer hosted in a borderless window at (%.0f,%.0f) %.0fx%.0f, ordered back; window.isVisible=%d occlusionState visible=%d screen=%s", win.frame.origin.x, win.frame.origin.y, win.frame.size.width, win.frame.size.height, win.isVisible, (win.occlusionState & NSWindowOcclusionStateVisible) != 0, win.screen ? "non-nil" : "nil"); }
        LOG("AVSampleBufferDisplayLayer created (superlayer=%p%s); sampleBufferRenderer=%p", (__bridge void *)layer.superlayer, useLayer >= 2 ? "" : ", not in any window", (__bridge void *)r); }
    else { r = [[AVSampleBufferVideoRenderer alloc] init]; LOG("AVSampleBufferVideoRenderer alloc/init = %p (no layer, no window)", (__bridge void *)r); }
    if (!r) return 1;
    AVSampleBufferRenderSynchronizer *sync = [[AVSampleBufferRenderSynchronizer alloc] init];
    [sync addRenderer:r];
    describe_source("synchronizer.timebase (video-only)", sync.timebase);
    LOG("renderer.timebase == synchronizer.timebase: %s ; status=%ld readyForMoreMediaData=%d hasSufficientMediaDataForReliablePlaybackStart=%d requiresFlushToResumeDecoding=%d", r.timebase == sync.timebase ? "same object" : "different object", (long)r.status, r.readyForMoreMediaData, r.hasSufficientMediaDataForReliablePlaybackStart, r.requiresFlushToResumeDecoding);
    if (@available(macOS 26.0, *)) { NSDictionary *rec = r.recommendedPixelBufferAttributes; LOG("recommendedPixelBufferAttributes = %s", [[[rec description] stringByReplacingOccurrencesOfString:@"\n" withString:@" "] UTF8String]); }
    __block int decodeFailures = 0;
    id obs = [[NSNotificationCenter defaultCenter] addObserverForName:AVSampleBufferVideoRendererDidFailToDecodeNotification object:nil queue:nil usingBlock:^(NSNotification *n) { decodeFailures++; LOG("DidFailToDecode notification: %s", [[n.userInfo description] UTF8String]); }];

    const int fps = 30; H264Src src; memset(&src, 0, sizeof src); int total = 600;
    if (compressed) { if (h264_open(&src, path)) { LOG("cannot open/parse %s", path); return 1; } total = (int)src.f.nsamples;
        CMVideoDimensions dm = CMVideoFormatDescriptionGetDimensions(src.fd); LOG("H.264 source: %d samples, %dx%d, timescale %u, NAL length size %d, first sample pts=%.4f dur=%.4f", total, dm.width, dm.height, src.f.timescale, src.nalLen, (double)(src.f.samples[0].dts + src.f.samples[0].cts) / src.f.timescale, (double)src.f.samples[0].duration / src.f.timescale); }
    static CVPixelBufferRef enq[600]; __block int next = 0, callbacks = 0; __block int lastLoggedNext = -1;
    dispatch_queue_t q = dispatch_queue_create("probe.enqueue", DISPATCH_QUEUE_SERIAL);
    [r requestMediaDataWhenReadyOnQueue:q usingBlock:^{
        int before = next; callbacks++;
        while (r.readyForMoreMediaData && next < total) {
            CMSampleBufferRef sb = compressed ? h264_sample((H264Src *)&src, (size_t)next) : make_pb_sample(next, fps, &enq[next]);
            [r enqueueSampleBuffer:sb]; CFRelease(sb); next++; }
        if (next != lastLoggedNext) { LOG("requestMediaData block call #%d: enqueued samples %d..%d (%d this call); readyForMoreMediaData now %d; timebase=%.4f", callbacks, before, next - 1, next - before, r.readyForMoreMediaData, CMTimeGetSeconds(CMTimebaseGetTime(sync.timebase))); lastLoggedNext = next; }
        if (next >= total) { [r stopRequestingMediaData]; LOG("all %d samples enqueued; stopRequestingMediaData", total); }
    }];
    spin(0.5);
    if (g_force && next == 0) { // the block was never called: enqueue anyway (the header says that is safe)
        int n = total < 90 ? total : 90; LOG("readyForMoreMediaData stayed NO and the block was never called; force-enqueueing %d samples directly", n);
        for (; next < n; next++) { CMSampleBufferRef sb = compressed ? h264_sample(&src, (size_t)next) : make_pb_sample(next, fps, &enq[next]); [r enqueueSampleBuffer:sb]; CFRelease(sb); }
        spin(0.3); }
    LOG("after 0.5 s at rate 0: enqueued=%d callbacks=%d status=%ld error=%s readyForMoreMediaData=%d hasSufficientMediaData=%d timebase=%.4f%s", next, callbacks, (long)r.status, r.error ? [[r.error description] UTF8String] : "nil", r.readyForMoreMediaData, r.hasSufficientMediaDataForReliablePlaybackStart, CMTimeGetSeconds(CMTimebaseGetTime(sync.timebase)), layer ? (layer.isReadyForDisplay ? " layer.readyForDisplay=1" : " layer.readyForDisplay=0") : "");
    report_displayed(r, "rate 0, before play", enq, next);

    double hostAtStart = now_s(); [sync setRate:1.0 time:kCMTimeZero]; LOG("setRate:1 time:0 called; sync.rate=%.1f", sync.rate);
    for (int i = 0; i < 6; i++) { spin(0.25); CMTime ct = [sync currentTime]; LOG("playing: host elapsed=%.4f synchronizer.currentTime=%.4f timebase rate=%.2f enqueued=%d status=%ld ready=%d", now_s() - hostAtStart, CMTimeGetSeconds(ct), CMTimebaseGetRate(sync.timebase), next, (long)r.status, r.readyForMoreMediaData);
        if (i == 1) report_displayed(r, "while rate=1", enq, next); }
    [sync setRate:0.0 time:kCMTimeInvalid]; spin(0.15);
    double paused = CMTimeGetSeconds([sync currentTime]); LOG("paused: sync.rate=%.1f currentTime=%.4f (expected displayed frame id for %d fps content: %d)", sync.rate, paused, fps, (int)(paused * fps));
    report_displayed(r, "rate 0, after pause", enq, next);
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [r loadVideoPerformanceMetricsWithCompletionHandler:^(AVVideoPerformanceMetrics *m) { if (m) LOG("AVVideoPerformanceMetrics: totalNumberOfFrames=%ld dropped=%ld corrupted=%ld optimizedCompositing=%ld totalAccumulatedFrameDelay=%.4f", (long)m.totalNumberOfFrames, (long)m.numberOfDroppedFrames, (long)m.numberOfCorruptedFrames, (long)m.numberOfFramesDisplayedUsingOptimizedCompositing, m.totalAccumulatedFrameDelay); else LOG("AVVideoPerformanceMetrics: nil"); dispatch_semaphore_signal(sem); }];
    for (int i = 0; i < 20 && dispatch_semaphore_wait(sem, DISPATCH_TIME_NOW); i++) spin(0.05);

    // host-time anchored start
    CMTime hostIn300 = CMTimeAdd(CMClockGetTime(CMClockGetHostTimeClock()), CMTimeMake(300, 1000)); double t1 = now_s();
    [sync setRate:1.0 time:CMTimeMake(1, 1) atHostTime:hostIn300]; LOG("setRate:1 time:1.0 atHostTime:(now + 0.3 s) called");
    for (int i = 0; i < 4; i++) { spin(0.2); LOG("  host elapsed since call=%.4f currentTime=%.4f (1.0 + elapsed - 0.3 = %.4f) timebase rate=%.2f", now_s() - t1, CMTimeGetSeconds([sync currentTime]), 1.0 + (now_s() - t1) - 0.3, CMTimebaseGetRate(sync.timebase)); }
    [sync setRate:0.0 time:kCMTimeInvalid]; spin(0.1);
    report_displayed(r, "after anchored play, rate 0", enq, next);
    LOG("final: status=%ld error=%s decodeFailures=%d enqueued=%d of %d, requestMediaData callbacks=%d", (long)r.status, r.error ? [[r.error description] UTF8String] : "nil", decodeFailures, next, total, callbacks);
    [r stopRequestingMediaData];
    [r flushWithRemovalOfDisplayedImage:YES completionHandler:^{ LOG("flushWithRemovalOfDisplayedImage completion"); }]; spin(0.2);
    report_displayed(r, "after flush with removal", enq, next);
    __block BOOL removed = NO; [sync removeRenderer:r atTime:kCMTimeInvalid completionHandler:^(BOOL did) { removed = did; }]; spin(0.2); LOG("removeRenderer completion didRemove=%d", removed);
    [[NSNotificationCenter defaultCenter] removeObserver:obs];
    if (win) { [layer removeFromSuperlayer]; [win orderOut:nil]; [win close]; }
    return 0;
}

static int run_audio(void) {
    AVSampleBufferAudioRenderer *a = [[AVSampleBufferAudioRenderer alloc] init]; a.muted = YES; a.volume = 0.0f;
    AVSampleBufferRenderSynchronizer *sync = [[AVSampleBufferRenderSynchronizer alloc] init];
    describe_source("synchronizer.timebase before adding any renderer", sync.timebase);
    [sync addRenderer:a];
    describe_source("synchronizer.timebase after adding the audio renderer", sync.timebase);
    LOG("audio renderer: muted=%d volume=%.1f status=%ld audioOutputDeviceUniqueID=%s", a.muted, a.volume, (long)a.status, a.audioOutputDeviceUniqueID ? "(set)" : "nil (default device)");
    AudioStreamBasicDescription asbd = {0}; asbd.mSampleRate = 48000; asbd.mFormatID = kAudioFormatLinearPCM; asbd.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked; asbd.mChannelsPerFrame = 2; asbd.mBitsPerChannel = 32; asbd.mBytesPerFrame = 8; asbd.mBytesPerPacket = 8; asbd.mFramesPerPacket = 1;
    CMAudioFormatDescriptionRef fd = NULL; CMAudioFormatDescriptionCreate(NULL, &asbd, 0, NULL, 0, NULL, NULL, &fd);
    const int chunk = 4800; // 100 ms of silence per sample buffer
    __block int64_t frames = 0; __block int callbacks = 0; const int64_t limit = 48000 * 60;
    dispatch_queue_t q = dispatch_queue_create("probe.audio", DISPATCH_QUEUE_SERIAL);
    [a requestMediaDataWhenReadyOnQueue:q usingBlock:^{
        int64_t before = frames; callbacks++;
        while (a.readyForMoreMediaData && frames < limit) {
            CMBlockBufferRef bb = NULL; CMBlockBufferCreateWithMemoryBlock(NULL, NULL, chunk * 8, NULL, NULL, 0, chunk * 8, kCMBlockBufferAssureMemoryNowFlag, &bb); CMBlockBufferFillDataBytes(0, bb, 0, chunk * 8);
            CMSampleBufferRef sb = NULL; CMAudioSampleBufferCreateReadyWithPacketDescriptions(NULL, bb, fd, chunk, CMTimeMake(frames, 48000), NULL, &sb);
            [a enqueueSampleBuffer:sb]; CFRelease(sb); CFRelease(bb); frames += chunk; }
        LOG("audio requestMediaData call #%d: enqueued %.2f s this call, %.2f s total; readyForMoreMediaData=%d; timebase=%.4f", callbacks, (double)(frames - before) / 48000, (double)frames / 48000, a.readyForMoreMediaData, CMTimeGetSeconds(CMTimebaseGetTime(sync.timebase)));
    }];
    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.5, false);
    LOG("after 0.5 s at rate 0: enqueued %.2f s; status=%ld error=%s hasSufficientMediaData=%d", (double)frames / 48000, (long)a.status, a.error ? [[a.error description] UTF8String] : "nil", a.hasSufficientMediaDataForReliablePlaybackStart);
    id obs = [[NSNotificationCenter defaultCenter] addObserverForName:AVSampleBufferRenderSynchronizerRateDidChangeNotification object:sync queue:nil usingBlock:^(NSNotification *n) { LOG("RateDidChange notification: sync.rate=%.2f timebase rate=%.2f time=%.4f", sync.rate, CMTimebaseGetRate(sync.timebase), CMTimeGetSeconds(CMTimebaseGetTime(sync.timebase))); }];
    double t0 = now_s(); [sync setRate:1.0 time:kCMTimeZero]; LOG("setRate:1 time:0 called (returned after %.3f ms); sync.rate=%.1f timebase rate=%.2f", (now_s() - t0) * 1000, sync.rate, CMTimebaseGetRate(sync.timebase));
    double firstMove = -1; for (int i = 0; i < 150; i++) { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, false); double tt = CMTimeGetSeconds(CMTimebaseGetTime(sync.timebase)); if (firstMove < 0 && tt > 0 && CMTimebaseGetRate(sync.timebase) != 0) { firstMove = now_s() - t0; LOG("timebase first observed moving %.1f ms after setRate (timebase=%.4f)", firstMove * 1000, tt); }
        if (i % 25 == 24) { CMClockRef host = CMClockGetHostTimeClock(); LOG("playing: host elapsed=%.4f currentTime=%.4f timebase rate=%.2f relative rate to host=%.9f enqueued=%.2f s", now_s() - t0, tt, CMTimebaseGetRate(sync.timebase), CMSyncGetRelativeRate(sync.timebase, host), (double)frames / 48000); } }
    describe_source("synchronizer.timebase while playing audio", sync.timebase);
    CMTime media2 = CMTimeMake(5, 1); CMTime asHost = CMSyncConvertTime(media2, sync.timebase, CMClockGetHostTimeClock()); LOG("CMSyncConvertTime(media 5.0 s -> host clock) = host now + %.4f s (currentTime=%.4f)", CMTimeGetSeconds(asHost) - CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock())), CMTimeGetSeconds([sync currentTime]));
    [sync setRate:0.0 time:kCMTimeInvalid]; CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.2, false);
    LOG("paused: currentTime=%.4f status=%ld error=%s callbacks=%d enqueued=%.2f s", CMTimeGetSeconds([sync currentTime]), (long)a.status, a.error ? [[a.error description] UTF8String] : "nil", callbacks, (double)frames / 48000);
    [a stopRequestingMediaData]; [a flush];
    __block BOOL removed = NO; [sync removeRenderer:a atTime:kCMTimeInvalid completionHandler:^(BOOL did) { removed = did; }]; CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.2, false);
    describe_source("synchronizer.timebase after removing the audio renderer", sync.timebase);
    [[NSNotificationCenter defaultCenter] removeObserver:obs]; CFRelease(fd);
    return 0;
}

static int mode_of(const char *s) { return !strcmp(s, "layer") ? 1 : !strcmp(s, "window-off") ? 2 : !strcmp(s, "window-on") ? 3 : 0; }

int main(int argc, char **argv) {
    @autoreleasepool {
        mach_timebase_info(&tbi); g_t0 = now_s(); g_force = argc > 2 && !strcmp(argv[argc - 1], "force"); if (g_force) argc--;
        if (argc >= 3 && !strcmp(argv[1], "pb")) return run_video(0, NULL, mode_of(argv[2]));
        if (argc >= 4 && !strcmp(argv[1], "h264")) return run_video(1, argv[2], mode_of(argv[3]));
        if (argc >= 2 && !strcmp(argv[1], "audio")) return run_audio();
        fprintf(stderr, "usage: p9_present pb renderer|layer | h264 FILE renderer|layer | audio\n"); return 2;
    }
}
