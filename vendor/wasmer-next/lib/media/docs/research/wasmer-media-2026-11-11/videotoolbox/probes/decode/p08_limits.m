// p08_limits.m - limits.
// usage: p08_limits sessions <stream.vts> [cap=64]   concurrent Require-hardware sessions, all kept actively decoding
//        p08_limits dims <stream.vts> ...            decode given streams with hardware required / default / software
//        p08_limits synth <w> <h> ...                hand-written H.264 (flat grey IDR + 2 all-skip P frames) of any size,
//                                                    for sizes the system encoder refuses to produce
#import "vtp.h"
#import <stdatomic.h>

typedef struct { atomic_int ok, err; atomic_int firstErr; int w, h; double mean; CVImageBufferRef last; } Ctx;

static void cb(void *ctx, void *frame, OSStatus status, VTDecodeInfoFlags info, CVImageBufferRef img, CMTime pts, CMTime dur) {
    Ctx *c = ctx;
    if (status || !img) { int z = 0; atomic_compare_exchange_strong(&c->firstErr, &z, status ? status : -1); atomic_fetch_add(&c->err, 1); return; }
    atomic_fetch_add(&c->ok, 1);
    c->w = (int)CVPixelBufferGetWidth(img); c->h = (int)CVPixelBufferGetHeight(img);
    @synchronized([NSObject class]) { if (c->last) CVPixelBufferRelease(c->last); c->last = CVPixelBufferRetain(img); }
}

// ---------- minimal H.264 writer ----------
typedef struct { NSMutableData *d; uint32_t acc; int n; } BW;
static void put(BW *b, uint32_t v, int bits) { for (int i = bits - 1; i >= 0; i--) { b->acc = (b->acc << 1) | ((v >> i) & 1); if (++b->n == 8) { uint8_t x = (uint8_t)b->acc; [b->d appendBytes:&x length:1]; b->acc = 0; b->n = 0; } } }
static void ue(BW *b, uint32_t v) { v++; int len = 0; for (uint32_t t = v; t > 1; t >>= 1) len++; put(b, 0, len); put(b, v, len + 1); }
static void trail(BW *b) { put(b, 1, 1); while (b->n) put(b, 0, 1); }
static NSData *nal(uint8_t hdr, NSData *rbsp) { // add emulation prevention
    NSMutableData *o = [NSMutableData dataWithBytes:&hdr length:1];
    const uint8_t *p = rbsp.bytes; int zeros = 0;
    for (NSUInteger i = 0; i < rbsp.length; i++) { if (zeros >= 2 && p[i] <= 3) { uint8_t e = 3; [o appendBytes:&e length:1]; zeros = 0; } [o appendBytes:&p[i] length:1]; zeros = p[i] == 0 ? zeros + 1 : 0; }
    return o;
}
static NSData *avcc_sample(NSData *n) { uint32_t l = (uint32_t)n.length; uint8_t h[4] = {l >> 24, l >> 16, l >> 8, l}; NSMutableData *o = [NSMutableData dataWithBytes:h length:4]; [o appendData:n]; return o; }

static VTPStream *synth(int w, int h) {
    int mw = (w + 15) / 16, mh = (h + 15) / 16, mbs = mw * mh;
    int level = mbs <= 8192 ? 40 : mbs <= 36864 ? 51 : 62;
    BW b = {[NSMutableData data], 0, 0};
    put(&b, 66, 8); put(&b, 0xC0, 8); put(&b, level, 8);
    ue(&b, 0); ue(&b, 0); ue(&b, 2); ue(&b, 1); put(&b, 0, 1); ue(&b, mw - 1); ue(&b, mh - 1); put(&b, 1, 1); put(&b, 1, 1);
    if (mw * 16 != w || mh * 16 != h) { put(&b, 1, 1); ue(&b, 0); ue(&b, (mw * 16 - w) / 2); ue(&b, 0); ue(&b, (mh * 16 - h) / 2); } else put(&b, 0, 1);
    put(&b, 0, 1); trail(&b);
    NSData *sps = nal(0x67, b.d);
    b = (BW){[NSMutableData data], 0, 0};
    ue(&b, 0); ue(&b, 0); put(&b, 0, 1); put(&b, 0, 1); ue(&b, 0); ue(&b, 0); ue(&b, 0); put(&b, 0, 1); put(&b, 0, 2); ue(&b, 0); ue(&b, 0); ue(&b, 0); put(&b, 1, 1); put(&b, 0, 1); put(&b, 0, 1); trail(&b);
    NSData *pps = nal(0x68, b.d);
    // IDR: every macroblock Intra16x16 DC prediction, no residual = one byte 0x27
    b = (BW){[NSMutableData data], 0, 0};
    ue(&b, 0); ue(&b, 7); ue(&b, 0); put(&b, 0, 4); ue(&b, 0); put(&b, 0, 1); put(&b, 0, 1); ue(&b, 0); ue(&b, 1);
    for (int i = 0; i < mbs; i++) put(&b, 0x27, 8);
    trail(&b);
    NSData *idr = nal(0x65, b.d);
    NSMutableArray *frames = [NSMutableArray arrayWithObject:avcc_sample(idr)];
    for (int f = 1; f <= 2; f++) { // P slice, all macroblocks skipped
        b = (BW){[NSMutableData data], 0, 0};
        ue(&b, 0); ue(&b, 5); ue(&b, 0); put(&b, f, 4); put(&b, 0, 1); put(&b, 0, 1); put(&b, 0, 1); ue(&b, 0); ue(&b, 1); ue(&b, mbs); trail(&b);
        [frames addObject:avcc_sample(nal(0x41, b.d))];
    }
    NSMutableData *cfg = [NSMutableData data];
    const uint8_t *s = sps.bytes;
    uint8_t head[] = {1, s[1], s[2], s[3], 0xFF, 0xE1, (uint8_t)(sps.length >> 8), (uint8_t)sps.length};
    [cfg appendBytes:head length:8]; [cfg appendData:sps];
    uint8_t ph[] = {1, (uint8_t)(pps.length >> 8), (uint8_t)pps.length};
    [cfg appendBytes:ph length:3]; [cfg appendData:pps];
    VTPStream *st = calloc(1, sizeof *st);
    st->codec = 'avc1'; st->width = w; st->height = h; st->timescale = 30000; st->nsamples = 3; st->config = cfg;
    st->samples = calloc(3, sizeof(VTPSample));
    for (int i = 0; i < 3; i++) { NSData *d = frames[i]; uint8_t *copy = malloc(d.length); memcpy(copy, d.bytes, d.length); st->samples[i] = (VTPSample){i * 1000, i * 1000, 1000, i == 0, (uint32_t)d.length, copy}; }
    return st;
}

static void try_dims(VTPStream *s, const char *name) {
    NSString *EN = (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder, *RQ = (__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder;
    NSArray *specs = @[@[@"require hardware", @{RQ: @YES}], @[@"default", [NSNull null]], @[@"software only", @{EN: @NO}]];
    CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
    size_t bytes = 0;
    for (uint32_t i = 0; i < s->nsamples; i++) bytes += s->samples[i].size;
    printf("== %s: %s %dx%d (%d macroblocks/CTB-16 units, %u samples, %zu bytes) ==\n", name, vtp_4cc(s->codec), s->width, s->height, ((s->width + 15) / 16) * ((s->height + 15) / 16), s->nsamples, bytes);
    for (NSArray *sp in specs) {
        Ctx c = {0};
        VTDecompressionOutputCallbackRecord rec = {cb, &c};
        VTDecompressionSessionRef ses = NULL;
        OSStatus st = VTDecompressionSessionCreate(NULL, fmt, sp[1] == [NSNull null] ? NULL : (__bridge CFDictionaryRef)sp[1], NULL, &rec, &ses);
        if (st) { printf("  %-17s create -> %d\n", [sp[0] UTF8String], (int)st); continue; }
        CFTypeRef hw = NULL;
        VTSessionCopyProperty(ses, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder, NULL, &hw);
        OSStatus callErr = 0;
        double t0 = vtp_now();
        for (uint32_t i = 0; i < s->nsamples; i++) { CMSampleBufferRef sb = vtp_sample(s, i, fmt); OSStatus ds = VTDecompressionSessionDecodeFrame(ses, sb, 0, NULL, NULL); if (ds && !callErr) callErr = ds; CFRelease(sb); }
        VTDecompressionSessionWaitForAsynchronousFrames(ses);
        double dt = vtp_now() - t0, mean = -1;
        OSType pf = 0;
        if (c.last) { // mean luma of a sparse grid (flat grey expected for the synthetic stream)
            pf = CVPixelBufferGetPixelFormatType(c.last);
            CVPixelBufferLockBaseAddress(c.last, kCVPixelBufferLock_ReadOnly);
            const uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(c.last, 0); size_t bpr = CVPixelBufferGetBytesPerRowOfPlane(c.last, 0); double sum = 0; long n = 0;
            if (y) for (int r = 0; r < c.h; r += 61) for (int x = 0; x < c.w; x += 67) { sum += y[r * bpr + x]; n++; }
            mean = n ? sum / n : -1;
            CVPixelBufferUnlockBaseAddress(c.last, kCVPixelBufferLock_ReadOnly);
            CVPixelBufferRelease(c.last);
        }
        printf("  %-17s create 0, usingHW=%s; first call error %d; frames ok %d/%u, callback errors %d (first %d); output %dx%d '%s' mean luma %.1f; %.1f ms/frame\n", [sp[0] UTF8String], hw == kCFBooleanTrue ? "yes" : "no",
               (int)callErr, atomic_load(&c.ok), s->nsamples, atomic_load(&c.err), atomic_load(&c.firstErr), c.w, c.h, vtp_4cc(pf), mean, dt * 1e3 / s->nsamples);
        VTDecompressionSessionInvalidate(ses);
        CFRelease(ses);
    }
    CFRelease(fmt);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 3) return 2;
        if (!strcmp(argv[1], "dims")) { for (int a = 2; a < argc; a++) try_dims(vtp_load(argv[a]), strrchr(argv[a], '/') + 1); return 0; }
        if (!strcmp(argv[1], "synth")) { for (int a = 2; a + 1 < argc; a += 2) { char name[64]; snprintf(name, sizeof name, "hand-written H.264 %sx%s", argv[a], argv[a + 1]); try_dims(synth(atoi(argv[a]), atoi(argv[a + 1])), name); } return 0; }
        if (!strcmp(argv[1], "sessions")) {
            VTPStream *s = vtp_load(argv[2]);
            int cap = argc > 3 ? atoi(argv[3]) : 64;
            if (cap > 64) cap = 64;
            CMVideoFormatDescriptionRef fmt = vtp_fmt_atoms(s, nil);
            NSDictionary *spec = @{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: @YES};
            static Ctx ctx[64];
            VTDecompressionSessionRef ses[64] = {0};
            uint32_t pos[64] = {0};
            int n = 0, failAt = -1;
            const char *failWhere = "";
            OSStatus failStatus = 0;
            double t0 = vtp_now();
            printf("== concurrent sessions: %s %s %dx%d, Require-hardware, cap %d ==\n", strrchr(argv[2], '/') + 1, vtp_4cc(s->codec), s->width, s->height, cap);
            for (; n < cap && failAt < 0; n++) {
                VTDecompressionOutputCallbackRecord rec = {cb, &ctx[n]};
                double c0 = vtp_now();
                OSStatus st = VTDecompressionSessionCreate(NULL, fmt, (__bridge CFDictionaryRef)spec, NULL, &rec, &ses[n]);
                double cdt = vtp_now() - c0;
                if (st) { failAt = n; failWhere = "VTDecompressionSessionCreate"; failStatus = st; break; }
                // new session: 8 frames; every older session: 1 more frame (all sessions stay mid-GOP and active)
                for (int k = 0; k <= n && failAt < 0; k++) {
                    int count = k == n ? 8 : 1;
                    for (int j = 0; j < count; j++) {
                        CMSampleBufferRef sb = vtp_sample(s, pos[k] % s->nsamples, fmt);
                        pos[k]++;
                        OSStatus ds = VTDecompressionSessionDecodeFrame(ses[k], sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL);
                        CFRelease(sb);
                        if (ds) { failAt = n; failWhere = "VTDecompressionSessionDecodeFrame (call)"; failStatus = ds; break; }
                    }
                }
                for (int k = 0; k <= n; k++) VTDecompressionSessionWaitForAsynchronousFrames(ses[k]);
                for (int k = 0; k <= n && failAt < 0; k++) if (atomic_load(&ctx[k].err)) { failAt = n; failWhere = "output callback"; failStatus = atomic_load(&ctx[k].firstErr); }
                if (n == 0 || n == 7 || n == 15 || n == 31 || n == 63 || cdt > 0.1) printf("  session #%d created in %.1f ms, all %d sessions decoding ok\n", n + 1, cdt * 1e3, n + 1);
            }
            if (failAt >= 0) printf("  FIRST FAILURE with %d sessions already open: %s -> %d\n", failAt, failWhere, (int)failStatus);
            else printf("  no failure: %d sessions open and decoding (probe cap reached) after %.1f s\n", n, vtp_now() - t0);
            int open = failAt >= 0 ? failAt + (ses[failAt] ? 1 : 0) : n;
            // aggregate throughput with every session fed round-robin for ~2 s
            if (failAt < 0 || !strcmp(failWhere, "VTDecompressionSessionCreate")) {
                int live = failAt >= 0 ? failAt : n, before = 0, after = 0, errs = 0;
                for (int k = 0; k < live; k++) before += atomic_load(&ctx[k].ok);
                double a0 = vtp_now(), c0 = vtp_cpu();
                // align every session to a key frame boundary first
                while (vtp_now() - a0 < 2.0)
                    for (int k = 0; k < live; k++) { CMSampleBufferRef sb = vtp_sample(s, pos[k] % s->nsamples, fmt); pos[k]++; VTDecompressionSessionDecodeFrame(ses[k], sb, kVTDecodeFrame_EnableAsynchronousDecompression, NULL, NULL); CFRelease(sb); }
                for (int k = 0; k < live; k++) VTDecompressionSessionWaitForAsynchronousFrames(ses[k]);
                double adt = vtp_now() - a0;
                for (int k = 0; k < live; k++) { after += atomic_load(&ctx[k].ok); errs += atomic_load(&ctx[k].err); }
                printf("  %d sessions fed round-robin for %.2f s: %d frames = %.0f fps aggregate = %.1f fps per session (%.2f x 60 fps each); callback errors %d; process CPU %.0f%% of one core\n", live, adt, after - before, (after - before) / adt, (after - before) / adt / live, (after - before) / adt / live / 60, errs, (vtp_cpu() - c0) / adt * 100);
            }
            for (int k = 0; k < open; k++) if (ses[k]) { VTDecompressionSessionInvalidate(ses[k]); CFRelease(ses[k]); if (ctx[k].last) CVPixelBufferRelease(ctx[k].last); }
            printf("  released %d sessions\n", open);
            return 0;
        }
    }
    return 2;
}
