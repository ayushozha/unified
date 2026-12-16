// p11_oop.m - where does decoding run? Observes, without privileges:
//   - which decoder helper processes exist before / during / after a session (libproc)
//   - CPU time consumed by this process and by the helper while decoding at real-time pace
//   - this process's threads while decoding
//   - which images VideoToolbox loaded into this process (a codec bundle in-process would mean in-process parsing)
// usage: p11_oop <stream.vts> [sw] [seconds=3]
#import "vtp.h"
#import "vtp_proc.h"
#import <mach/mach.h>
#import <mach-o/dyld.h>
#import <stdatomic.h>

static atomic_int gOK, gErr;
static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    if (status == 0 && img) atomic_fetch_add(&gOK, 1); else atomic_fetch_add(&gErr, 1);
}

static Helper gBase[64];
static int gNBase = -1;
static void show(const char *when, Helper *h, int n) {
    int dec = 0, enc = 0;
    for (int i = 0; i < n; i++) { if (strstr(h[i].name, "VTDecoder")) dec++; if (strstr(h[i].name, "VTEncoder")) enc++; }
    printf("  helper processes %s: %d VTDecoderXPCService, %d VTEncoderXPCService system-wide (other clients' included).%s", when, dec, enc, gNBase < 0 ? "" : " Not present before this process touched VideoToolbox:");
    if (gNBase < 0) { gNBase = n; memcpy(gBase, h, sizeof(Helper) * n); printf("\n"); return; }
    for (int i = 0; i < n; i++) { int seen = 0; for (int j = 0; j < gNBase; j++) if (gBase[j].pid == h[i].pid) seen = 1; if (seen) continue; printf(" [%s pid=%d ppid=%d uid=%u cpu=%s]", h[i].name, h[i].pid, h[i].ppid, h[i].uid, h[i].ok ? [[NSString stringWithFormat:@"%.3fs", h[i].cpu] UTF8String] : "unreadable"); }
    printf("\n");
}

static void threads(const char *when) {
    thread_act_array_t list;
    mach_msg_type_number_t cnt = 0;
    if (task_threads(mach_task_self(), &list, &cnt) != KERN_SUCCESS) return;
    printf("  threads in this process %s (%u):", when, cnt);
    for (mach_msg_type_number_t i = 0; i < cnt; i++) {
        thread_extended_info_data_t ei;
        mach_msg_type_number_t c = THREAD_EXTENDED_INFO_COUNT;
        thread_identifier_info_data_t ii;
        mach_msg_type_number_t c2 = THREAD_IDENTIFIER_INFO_COUNT;
        const char *name = "";
        if (thread_info(list[i], THREAD_EXTENDED_INFO, (thread_info_t)&ei, &c) == KERN_SUCCESS) name = ei.pth_name;
        uint64_t tid = 0;
        if (thread_info(list[i], THREAD_IDENTIFIER_INFO, (thread_info_t)&ii, &c2) == KERN_SUCCESS) tid = ii.thread_id;
        printf(" [%llu \"%s\"]", tid, name[0] ? name : "(unnamed)");
        mach_port_deallocate(mach_task_self(), list[i]);
    }
    printf("\n");
    vm_deallocate(mach_task_self(), (vm_address_t)list, cnt * sizeof(thread_act_t));
}

int main(int argc, char **argv) {
    @autoreleasepool {
        VTPStream *s = vtp_load(argv[1]);
        BOOL sw = argc > 2 && !strcmp(argv[2], "sw");
        double seconds = argc > 3 ? atof(argv[3]) : 3;
        printf("== %s: %s %dx%d, %s decoder, this pid=%d ==\n", strrchr(argv[1], '/') + 1, vtp_4cc(s->codec), s->width, s->height, sw ? "software" : "default", getpid());
        Helper before[32], during[32], after[32];
        int nb = helpers(before, 32);
        show("before any VideoToolbox call", before, nb);
        uint32_t img0 = _dyld_image_count();
        NSMutableSet *had = [NSMutableSet set];
        for (uint32_t i = 0; i < img0; i++) [had addObject:@(_dyld_get_image_name(i))];

        CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
        VTDecompressionOutputCallbackRecord rec = {cb, NULL};
        VTDecompressionSessionRef ses = NULL;
        NSDictionary *spec = sw ? @{(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: @NO} : nil;
        OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses);
        if (st) { printf("create -> %d\n", (int)st); return 1; }
        CFTypeRef sand = NULL, hw = NULL;
        OSStatus s1 = VTSessionCopyProperty(ses, CFSTR("UsingSandboxedVideoDecoder"), NULL, &sand);
        VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
        printf("  session: UsingHardwareAcceleratedVideoDecoder=%s, UsingSandboxedVideoDecoder (undocumented key)=%s (status %d)\n", hw == kCFBooleanTrue ? "true" : "false/absent", sand ? vtp_cfstr(sand) : "(null)", (int)s1);
        int nd0 = helpers(during, 32);
        show("right after VTDecompressionSessionCreate", during, nd0);
        pid_t mine = new_decoder_helper(before, nb);
        printf("  responsible pid (responsibility_get_pid_responsible_for_pid): helper %d -> %d; this process %d -> %d\n", mine, responsibility_get_pid_responsible_for_pid ? responsibility_get_pid_responsible_for_pid(mine) : -1, getpid(), responsibility_get_pid_responsible_for_pid ? responsibility_get_pid_responsible_for_pid(getpid()) : -1);
        int okc = 0;
        double h0 = mine > 0 ? pid_cpu(mine, &okc) : 0;

        // decode at the stream's own frame rate for N seconds (loop the stream; every loop starts on a key frame)
        double fps = (double)s->timescale / s->samples[0].dur, t0 = vtp_now(), c0 = vtp_cpu();
        int total = (int)(seconds * fps), shown = 0;
        for (int i = 0; i < total; i++) {
            CMSampleBufferRef sb = vtp_sample(s, i % s->nsamples, fmt);
            VTDecompressionSessionDecodeFrame(ses, sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL);
            CFRelease(sb);
            if (i == total / 2 && !shown) { shown = 1; threads("while decoding"); int nd = helpers(during, 32); show("while decoding", during, nd); fflush(stdout); char cmd[256]; snprintf(cmd, sizeof cmd, "ps -o pid,ppid,user,%%cpu,rss,comm -p %d,%d | sed 's/^/  ps: /'", getpid(), mine); system(cmd); }
            double due = t0 + (i + 1) / fps, now = vtp_now();
            if (due > now) usleep((useconds_t)((due - now) * 1e6));
        }
        VTDecompressionSessionWaitForAsynchronousFrames(ses);
        double dt = vtp_now() - t0, dc = vtp_cpu() - c0;
        double h1 = mine > 0 ? pid_cpu(mine, &okc) : 0;
        printf("  decoded %d frames at %.0f fps for %.2f s: ok %d err %d; CPU of this process %.3f s = %.1f%% of one core", total, fps, dt, atomic_load(&gOK), atomic_load(&gErr), dc, dc / dt * 100);
        if (mine > 0 && okc) printf("; CPU of the helper pid %d over the same interval %.3f s = %.1f%% of one core", mine, h1 - h0, (h1 - h0) / dt * 100);
        else printf("; helper CPU not readable (pid %d)", mine);
        printf("\n");

        uint32_t img1 = _dyld_image_count();
        printf("  images loaded into this process by VideoToolbox use: %u new (of %u). Codec-looking ones:", img1 - img0, img1);
        int shownImgs = 0;
        for (uint32_t i = 0; i < img1; i++) {
            NSString *n = @(_dyld_get_image_name(i));
            if ([had containsObject:n]) continue;
            NSString *l = n.lowercaseString;
            if ([l containsString:@"video/plug-ins"] || [l containsString:@"codec"] || [l containsString:@"appleavd"] || [l containsString:@"gva"] || [l containsString:@"vcp"] || [l containsString:@"h264"] || [l containsString:@"hevc"] || [l containsString:@"av1"] || [l containsString:@"vp9"] || [l containsString:@"vpx"]) { printf(" %s", n.lastPathComponent.UTF8String); shownImgs++; }
        }
        if (!shownImgs) printf(" (none)");
        printf("\n");
        VTDecompressionSessionInvalidate(ses);
        CFRelease(ses);
        usleep(1500 * 1000);
        int na = helpers(after, 32);
        show("1.5 s after Invalidate + release", after, na);
    }
    return 0;
}
