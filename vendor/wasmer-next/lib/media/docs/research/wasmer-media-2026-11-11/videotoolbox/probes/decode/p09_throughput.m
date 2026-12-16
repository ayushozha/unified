// p09_throughput.m - decode speed and CPU, with and without a CPU copy of both planes.
// usage: p09_throughput <stream.vts> [sw]
// For each of {as fast as possible, paced at the stream's frame rate} x {frame handle only, lock + memcpy of both planes}:
//   frames per second, CPU of this process and of its VTDecoderXPCService helper as % of one core.
// Kernel-side work (the hardware decoder driver) is not attributed to either process and is not visible here.
#import "vtp.h"
#import "vtp_proc.h"
#import <stdatomic.h>

static atomic_int gOK, gErr;
static int gCopy;
static uint8_t *gDst;
static size_t gDstCap;
static atomic_ullong gCopied;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    if (status || !img) { atomic_fetch_add(&gErr, 1); return; }
    atomic_fetch_add(&gOK, 1);
    if (!gCopy) return;
    CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    size_t off = 0, np = CVPixelBufferGetPlaneCount(img);
    for (size_t p = 0; p < np; p++) {
        size_t n = CVPixelBufferGetBytesPerRowOfPlane(img, p) * CVPixelBufferGetHeightOfPlane(img, p);
        if (off + n <= gDstCap) memcpy(gDst + off, CVPixelBufferGetBaseAddressOfPlane(img, p), n);
        off += n;
    }
    atomic_fetch_add(&gCopied, off);
    CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        VTPStream *s = vtp_load(argv[1]);
        BOOL sw = argc > 2 && !strcmp(argv[2], "sw");
        double fps = (double)s->timescale / s->samples[0].dur;
        gDstCap = (size_t)s->width * (s->height + 64) * 4;
        gDst = malloc(gDstCap);
        memset(gDst, 1, gDstCap);
        Helper before[64];
        int nb = helpers(before, 64);
        CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
        NSMutableDictionary *spec = [NSMutableDictionary dictionary];
        if (sw) spec[(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder] = @NO;
        NSDictionary *attrs = @{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}};
        size_t bytes = 0;
        for (uint32_t i = 0; i < s->nsamples; i++) bytes += s->samples[i].size;
        printf("== %s: %s %dx%d @ %.0f fps, %.1f Mbit/s, %s decoder, output '420v' ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(s->codec), s->width, s->height, fps, bytes * 8.0 * fps / s->nsamples / 1e6, sw ? "software" : "hardware");
        for (int paced = 0; paced <= 1; paced++) {
            for (int copy = 0; copy <= 1; copy++) {
                VTDecompressionOutputCallbackRecord rec = {cb, NULL};
                VTDecompressionSessionRef ses = NULL;
                OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, (__bridge CFDictionaryRef)attrs, &rec, &ses);
                if (st) { printf("create -> %d\n", (int)st); return 1; }
                static pid_t helper = 0;
                if (!helper) helper = new_decoder_helper(before, nb);
                // warm up one GOP
                gCopy = copy;
                for (uint32_t i = 0; i < 30 && i < s->nsamples; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL); CFRelease(sb); }
                VTDecompressionSessionWaitForAsynchronousFrames(ses);
                atomic_store(&gOK, 0); atomic_store(&gErr, 0); atomic_store(&gCopied, 0);
                int total = paced ? (int)(4 * fps) : (int)s->nsamples * (sw && s->width > 2000 ? 2 : 5), hok = 0;
                double t0 = vtp_now(), c0 = vtp_cpu(), h0 = helper > 0 ? pid_cpu(helper, &hok) : 0;
                for (int i = 0; i < total; i++) {
                    CMSampleBufferRef sb = vtp_sample(s, i % s->nsamples, fmt);
                    VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL);
                    CFRelease(sb);
                    if (paced) { double due = t0 + (i + 1) / fps, now = vtp_now(); if (due > now) usleep((useconds_t)((due - now) * 1e6)); }
                }
                VTDecompressionSessionWaitForAsynchronousFrames(ses);
                double dt = vtp_now() - t0, dc = vtp_cpu() - c0, dh = helper > 0 ? pid_cpu(helper, &hok) - h0 : 0;
                printf("  %-22s %-28s %5d frames in %6.2f s = %6.0f fps (%5.1fx real time); CPU: this process %5.1f%%, helper %5.1f%%, sum %5.1f%% of one core; %.2f ms CPU/frame; errors %d%s\n",
                       paced ? "paced at stream rate," : "as fast as possible,", copy ? "lock + memcpy both planes:" : "frame handle only:", total, dt, total / dt, total / dt / fps,
                       dc / dt * 100, dh / dt * 100, (dc + dh) / dt * 100, (dc + dh) * 1e3 / total, atomic_load(&gErr),
                       copy ? [[NSString stringWithFormat:@"; copied %.1f MB/frame", (double)atomic_load(&gCopied) / total / 1e6] UTF8String] : "");
                VTDecompressionSessionInvalidate(ses);
                CFRelease(ses);
            }
        }
    }
    return 0;
}
