// p07_hwsel.m - hardware selection and capability.
// usage: p07_hwsel caps
//        p07_hwsel spec <stream.vts> ...      (create with each decoder specification, read back UsingHardware..., time a decode)
//        p07_hwsel props <stream.vts> [sw]    (dump VTSessionCopySupportedPropertyDictionary and current values)
#import "vtp.h"
#import <stdatomic.h>

static atomic_int gOK, gErr;
static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    if (status == 0 && img) atomic_fetch_add(&gOK, 1); else atomic_fetch_add(&gErr, 1);
}

static void caps(const char *when) {
    const char *codecs[] = {"avc1", "hvc1", "muxa", "dvh1", "vp09", "vp08", "av01", "mp4v", "mp2v", "mp1v", "h263", "jpeg", "apcn", "ap4h"};
    printf("  VTIsHardwareDecodeSupported %s:", when);
    for (size_t i = 0; i < sizeof codecs / sizeof *codecs; i++) printf(" %s=%d", codecs[i], VTIsHardwareDecodeSupported(vtp_fourcc(codecs[i])));
    printf("\n");
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return 2;
        NSString *EN = (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder, *RQ = (__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder;
        if (!strcmp(argv[1], "caps")) {
            caps("at process start                       ");
            VTRegisterSupplementalVideoDecoderIfAvailable('vp09');
            caps("after RegisterSupplemental('vp09')     ");
            VTRegisterSupplementalVideoDecoderIfAvailable('vp08');
            VTRegisterSupplementalVideoDecoderIfAvailable('av01');
            VTRegisterProfessionalVideoWorkflowVideoDecoders();
            caps("after Register('vp08','av01') + ProVideo");
            printf("  VTIsStereoMVHEVCDecodeSupported = %d\n", VTIsStereoMVHEVCDecodeSupported());
            return 0;
        }
        if (!strcmp(argv[1], "spec")) {
            VTRegisterSupplementalVideoDecoderIfAvailable('vp09');
            for (int a = 2; a < argc; a++) {
                VTPStream *s = vtp_load(argv[a]);
                CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
                printf("== %s: %s %dx%d, %u samples ==\n", strrchr(argv[a], '/') + 1, vtp_4cc(s->codec), s->width, s->height, s->nsamples);
                NSArray *specs = @[@[@"NULL", [NSNull null]], @[@"Enable=true", @{EN: @YES}], @[@"Require=true", @{RQ: @YES}], @[@"Enable=true, Require=true", @{EN: @YES, RQ: @YES}], @[@"Enable=false", @{EN: @NO}], @[@"Enable=false, Require=true", @{EN: @NO, RQ: @YES}]];
                for (NSArray *sp in specs) {
                    NSDictionary *spec = sp[1] == [NSNull null] ? nil : sp[1];
                    VTDecompressionOutputCallbackRecord rec = {cb, NULL};
                    VTDecompressionSessionRef ses = NULL;
                    double t0 = vtp_now();
                    OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses);
                    double tc = vtp_now() - t0;
                    if (st) { printf("  spec %-28s create -> %d\n", [sp[0] UTF8String], (int)st); continue; }
                    CFTypeRef hw = NULL;
                    OSStatus ps = VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
                    atomic_store(&gOK, 0); atomic_store(&gErr, 0);
                    int loops = s->nsamples >= 100 ? 2 : 1;
                    double t1 = vtp_now(), c1 = vtp_cpu();
                    for (int l = 0; l < loops; l++)
                        for (uint32_t i = 0; i < s->nsamples; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL); CFRelease(sb); }
                    VTDecompressionSessionWaitForAsynchronousFrames(ses);
                    double dt = vtp_now() - t1, dc = vtp_cpu() - c1;
                    int n = loops * (int)s->nsamples;
                    printf("  spec %-28s create 0 (%.1f ms); UsingHardwareAcceleratedVideoDecoder=%s (read status %d); %d/%d frames ok; %.0f fps as fast as possible, process CPU %.2f ms/frame (%.0f%% of one core while decoding)\n",
                           [sp[0] UTF8String], tc * 1e3, hw == kCFBooleanTrue ? "true" : hw == kCFBooleanFalse ? "false" : "(null)", (int)ps, atomic_load(&gOK), n, n / dt, dc * 1e3 / n, dc / dt * 100);
                    VTDecompressionSessionInvalidate(ses);
                    CFRelease(ses);
                }
            }
            return 0;
        }
        if (!strcmp(argv[1], "props")) {
            VTPStream *s = vtp_load(argv[2]);
            BOOL sw = argc > 3 && !strcmp(argv[3], "sw");
            CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
            VTDecompressionOutputCallbackRecord rec = {cb, NULL};
            VTDecompressionSessionRef ses = NULL;
            OSStatus st = VTDecompressionSessionCreate(NULL, fmt, sw ? (__bridge CFDictionaryRef)@{EN: @NO} : NULL, NULL, &rec, &ses);
            if (st) { printf("create -> %d\n", (int)st); return 1; }
            CMSampleBufferRef sb = vtp_sample(s, 0, fmt);
            VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL);
            CFDictionaryRef sup = NULL;
            st = VTSessionCopySupportedPropertyDictionary(ses, &sup);
            NSDictionary *d = (__bridge NSDictionary *)sup;
            printf("== %s %s %dx%d (%s): VTSessionCopySupportedPropertyDictionary -> %d, %lu keys ==\n", strrchr(argv[2], '/') + 1, vtp_4cc(s->codec), s->width, s->height, sw ? "software" : "default", (int)st, (unsigned long)d.count);
            for (NSString *k in [d.allKeys sortedArrayUsingSelector:@selector(compare:)]) {
                CFTypeRef v = NULL;
                OSStatus ps = VTSessionCopyProperty(ses, (__bridge CFStringRef)k, NULL, &v);
                id info = d[k];
                NSString *rw = [info isKindOfClass:NSDictionary.class] ? info[(__bridge NSString *)kVTPropertyReadWriteStatusKey] : nil;
                char val[200];
                snprintf(val, sizeof val, "%s", ps ? "" : vtp_cfstr(v));
                if (strlen(val) > 110) strcpy(val + 107, "...");
                printf("  %-52s %-9s value: %s%s\n", k.UTF8String, rw ? rw.UTF8String : "?", ps ? [[NSString stringWithFormat:@"(copy -> %d)", (int)ps] UTF8String] : val, "");
                if (v) CFRelease(v);
            }
            VTDecompressionSessionInvalidate(ses);
            return 0;
        }
    }
    return 2;
}
