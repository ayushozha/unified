// Probe 5: back-pressure and latency.
// Usage: p5_backpressure latency | complete | burst | overload | thread | flushrace
#import "vtcommon.h"

typedef struct { const char *name; CMVideoCodecType codec; int kind; bool ll; } Enc;
static Enc ENCS[] = {
    {"h264-hw", 'avc1', ENC_HW, false}, {"h264-sw", 'avc1', ENC_SW, false},
    {"hevc-hw", 'hvc1', ENC_HW, false}, {"hevc-sw", 'hvc1', ENC_SW, false},
    {"h264-ll", 'avc1', ENC_ANY, true}, {"hevc-ll", 'hvc1', ENC_ANY, true},
};
enum { NENC = 6 };
static NSDictionary *spec_for(Enc e) {
    NSMutableDictionary *d = enc_spec((EncKind)e.kind);
    if (e.ll) d[(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
    return d;
}
static NSArray *with(NSArray *a, NSArray *b) { return [a arrayByAddingObjectsFromArray:b]; }
static NSArray *base(void) { return @[ @[(id)kVTCompressionPropertyKey_MaxKeyFrameInterval, @600], @[(id)kVTCompressionPropertyKey_ExpectedFrameRate, @30], @[(id)kVTCompressionPropertyKey_AverageBitRate, @2000000] ]; }
static int pending(VTCompressionSessionRef s) { OSStatus st; NSNumber *n = copy_prop(s, kVTCompressionPropertyKey_NumberOfPendingFrames, &st); return st == noErr && n ? n.intValue : -1; }

typedef struct { double t_submit[1024], t_return[1024]; int out_at_return[1024], pending_at_return[1024]; VTEncodeInfoFlags flags[1024]; OSStatus st[1024]; } Timeline;

// Submits n frames; fps_pace==0 means as fast as possible. Does NOT call CompleteFrames.
static void submit(VTCompressionSessionRef s, Collector *c, FrameRing *ring, int first, int n, int fps_pace, Timeline *tl, double t0) {
    for (int i = first; i < first + n; i++) {
        if (fps_pace) { double due = t0 + (double)(i - first) / fps_pace; double d = due - now_s(); if (d > 0) usleep((useconds_t)(d * 1e6)); }
        tl->t_submit[i] = now_s();
        tl->st[i] = encode_idx(s, ring_at(ring, i), i, 30, nil, &tl->flags[i]);
        tl->t_return[i] = now_s();
        tl->out_at_return[i] = collector_count(c);
        tl->pending_at_return[i] = pending(s);
    }
}

static void t_latency(void) {
    const int W = 640, H = 360, N = 60;
    printf("### latency: %dx%d, %d frames submitted at 30 fps (33.3 ms apart), no CompleteFrames until the end\n", W, H, N);
    printf("    held = (frames submitted) - (frames output) sampled when each EncodeFrame call returns; lat = callback time - submit time of the same source frame\n");
    struct { const char *name; NSArray *extra; } cfgs[] = {
        {"default(reorder on)", @[]},
        {"noReorder", @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]},
        {"RealTime+noReorder", @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]},
        {"RealTime+reorder", @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @YES] ]},
    };
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 16);
    for (int k = 0; k < NENC; k++) for (int cf = 0; cf < 4; cf++) @autoreleasepool {
        if (ENCS[k].ll && cf != 2) continue;
        Collector c; collector_init(&c, false); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base(), cfgs[cf].extra), &c, &st, &nf, false);
        if (!s) continue;
        VTCompressionSessionPrepareToEncodeFrames(s);
        static Timeline tl; memset(&tl, 0, sizeof tl);
        submit(s, &c, &ring, 0, N, 30, &tl, now_s());
        int before = collector_count(&c);
        double tc = now_s(); VTCompressionSessionCompleteFrames(s, kCMTimeInvalid); double complete_ms = (now_s() - tc) * 1000;
        int held_max = 0, held_steady = 0, pend_max = 0; double call_max = 0;
        for (int i = 0; i < N; i++) { int held = i + 1 - tl.out_at_return[i]; if (held > held_max) held_max = held; if (i == N - 1) held_steady = held; if (tl.pending_at_return[i] > pend_max) pend_max = tl.pending_at_return[i]; double d = (tl.t_return[i] - tl.t_submit[i]) * 1000; if (d > call_max) call_max = d; }
        // per-frame latency for frames that came out before CompleteFrames
        double lat_sum = 0, lat_max = 0, lat_min = 1e9; int nl = 0;
        for (int i = 0; i < before; i++) { OutRec *r = &c.recs[i]; double l = (r->t_out - tl.t_submit[r->src_index]) * 1000; lat_sum += l; if (l > lat_max) lat_max = l; if (l < lat_min) lat_min = l; nl++; }
        int first_out_after = -1; for (int i = 0; i < N; i++) if (tl.out_at_return[i] >= 2) { first_out_after = i + 1; break; } // frames submitted when the 2nd output existed
        printf("latency %-8s %-20s out before Complete=%2d/%d  held: max=%d at-end=%d  NumberOfPendingFrames max=%d  lat ms min/avg/max=%.1f/%.1f/%.1f  2nd output appeared after %d submits  EncodeFrame call max=%.1f ms  CompleteFrames took %.1f ms and released %d\n",
               ENCS[k].name, cfgs[cf].name, before, N, held_max, held_steady, pend_max, nl ? lat_min : 0, nl ? lat_sum / nl : 0, lat_max, first_out_after, call_max, complete_ms, collector_count(&c) - before);
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

static void t_complete(void) {
    const int W = 640, H = 360;
    printf("### CompleteFrames semantics (640x360, reordering ON, frames paced at 30 fps)\n");
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 16);
    for (int k = 0; k < 4; k++) @autoreleasepool {
        Collector c; collector_init(&c, true); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base(), @[ @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @YES] ]), &c, &st, &nf, false);
        static Timeline tl; memset(&tl, 0, sizeof tl);
        submit(s, &c, &ring, 0, 20, 30, &tl, now_s());
        int n0 = collector_count(&c);
        // (1) numeric: complete up to and including pts of frame 9
        double t = now_s(); OSStatus r1 = VTCompressionSessionCompleteFrames(s, CMTimeMake(9, 30)); double ms1 = (now_s() - t) * 1000;
        int n1 = collector_count(&c); int maxsrc1 = -1, missing_le9 = 0; bool seen[64] = {0};
        for (int i = 0; i < n1; i++) { seen[c.recs[i].src_index] = true; if (c.recs[i].src_index > maxsrc1) maxsrc1 = c.recs[i].src_index; }
        for (int i = 0; i <= 9; i++) if (!seen[i]) missing_le9++;
        // (2) non-numeric: everything
        t = now_s(); OSStatus r2 = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid); double ms2 = (now_s() - t) * 1000;
        int n2 = collector_count(&c);
        // (3) keep encoding after the flush: is the next frame a key frame? does output resume?
        submit(s, &c, &ring, 20, 20, 30, &tl, now_s());
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        int n3 = collector_count(&c); int keys_after = 0, first_key_after = -1; bool f20key = false;
        for (int i = n2; i < n3; i++) if (c.recs[i].sbuf && c.recs[i].not_sync != 1) { keys_after++; if (first_key_after < 0) first_key_after = c.recs[i].src_index; if (c.recs[i].src_index == 20) f20key = true; }
        // (4) a second CompleteFrames with nothing pending
        t = now_s(); OSStatus r4 = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid); double ms4 = (now_s() - t) * 1000;
        NSMutableString *pat = [NSMutableString string];
        for (int i = 0; i < n3; i++) { if (i == n0 || i == n1 || i == n2) [pat appendString:@"|"]; [pat appendFormat:@"%s%d", (c.recs[i].sbuf && c.recs[i].not_sync != 1) ? "K" : "", c.recs[i].src_index]; [pat appendString:@" "]; }
        printf("complete %-8s after 20 submits: %d out | CompleteFrames(pts of frame 9)=%s %.1f ms -> %d out, highest src=%d, frames<=9 still missing=%d | CompleteFrames(invalid)=%s %.1f ms -> %d out | 20 more frames: %d out total, key frames among them=%d (frame 20 key=%d) | idle CompleteFrames=%s %.2f ms\n",
               ENCS[k].name, n0, vt_err_name(r1), ms1, n1, maxsrc1, missing_le9, vt_err_name(r2), ms2, n2, n3, keys_after, f20key, vt_err_name(r4), ms4);
        printf("         output order (src index, K=key, | = the three CompleteFrames boundaries): %s\n", pat.UTF8String);
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

static void t_burst(void) {
    const int W = 1920, H = 1080, N = 300;
    printf("### burst: %dx%d, %d frames submitted with no pacing (PTS still 1/30 s apart)\n", W, H, N);
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 12);
    struct { const char *name; bool rt; double block; } modes[] = { {"RealTime=false", false, 0}, {"RealTime=true", true, 0}, {"RealTime=true, callback sleeps 20 ms", true, 0.020}, {"RealTime=false, callback sleeps 20 ms", false, 0.020} };
    int encs[] = {0, 2, 4, 1};
    for (int e = 0; e < 4; e++) for (int m = 0; m < 4; m++) @autoreleasepool {
        int k = encs[e]; int n = N; if (modes[m].block > 0) n = 120;
        Collector c; collector_init(&c, false); c.block_s = modes[m].block; OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base(), @[ @[(id)kVTCompressionPropertyKey_RealTime, modes[m].rt ? @YES : @NO], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), &c, &st, &nf, false);
        if (!s) continue;
        VTCompressionSessionPrepareToEncodeFrames(s);
        static Timeline tl; memset(&tl, 0, sizeof tl);
        double t0 = now_s();
        submit(s, &c, &ring, 0, n, 0, &tl, t0);
        double t_submitted = now_s();
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        double t_done = now_s();
        int held_max = 0, pend_max = 0, dropped = 0, sync_flag = 0, errs = 0; double call_max = 0, call_sum = 0;
        for (int i = 0; i < n; i++) { int held = i + 1 - tl.out_at_return[i]; if (held > held_max) held_max = held; if (tl.pending_at_return[i] > pend_max) pend_max = tl.pending_at_return[i]; double d = (tl.t_return[i] - tl.t_submit[i]) * 1000; call_sum += d; if (d > call_max) call_max = d; if (tl.flags[i] & kVTEncodeInfo_FrameDropped) dropped++; if (!(tl.flags[i] & kVTEncodeInfo_Asynchronous)) sync_flag++; if (tl.st[i] != noErr) errs++; }
        int cb_dropped = 0, outs = 0; for (int i = 0; i < c.count; i++) { if (c.recs[i].flags & kVTEncodeInfo_FrameDropped || c.recs[i].bytes == 0) cb_dropped++; else outs++; }
        printf("burst %-8s %-38s submit loop %.0f ms (%.2f ms/call avg, %.1f max), all output at %.0f ms; held max=%d; NumberOfPendingFrames max=%d; outputs=%d dropped(cb)=%d dropped(sync flag)=%d EncodeFrame errors=%d; calls without Asynchronous flag=%d/%d\n",
               ENCS[k].name, modes[m].name, (t_submitted - t0) * 1000, call_sum / n, call_max, (t_done - t0) * 1000, held_max, pend_max, outs, cb_dropped, dropped, errs, sync_flag, n);
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

static void t_overload(void) {
    const int W = 1920, H = 1080, N = 45;
    printf("### overload: HEVC software 1080p (measured well below 30 fps) fed %d frames at 30 fps\n", N);
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 12);
    for (int rt = 0; rt < 2; rt++) @autoreleasepool {
        Collector c; collector_init(&c, false); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, 'hvc1', enc_spec(ENC_SW), nil, with(base(), @[ @[(id)kVTCompressionPropertyKey_RealTime, rt ? @YES : @NO], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), &c, &st, &nf, false);
        static Timeline tl; memset(&tl, 0, sizeof tl);
        double t0 = now_s();
        submit(s, &c, &ring, 0, N, 30, &tl, t0);
        double t_sub = now_s(); int out_at_sub = collector_count(&c);
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        double t_done = now_s();
        int held_max = 0, pend_max = 0, dropped = 0; double call_max = 0, call_sum = 0;
        for (int i = 0; i < N; i++) { int held = i + 1 - tl.out_at_return[i]; if (held > held_max) held_max = held; if (tl.pending_at_return[i] > pend_max) pend_max = tl.pending_at_return[i]; double d = (tl.t_return[i] - tl.t_submit[i]) * 1000; call_sum += d; if (d > call_max) call_max = d; if (tl.flags[i] & kVTEncodeInfo_FrameDropped) dropped++; }
        int cb_dropped = 0, outs = 0; for (int i = 0; i < c.count; i++) { if (c.recs[i].flags & kVTEncodeInfo_FrameDropped || c.recs[i].bytes == 0) cb_dropped++; else outs++; }
        printf("overload hevc-sw RealTime=%d: submit loop took %.0f ms for a %.0f ms timeline (EncodeFrame avg %.1f ms, max %.1f ms); outputs when submit loop ended=%d; held max=%d; pending max=%d; final outputs=%d dropped=%d/%d; drained at %.0f ms\n",
               rt, (t_sub - t0) * 1000, N / 30.0 * 1000, call_sum / N, call_max, out_at_sub, held_max, pend_max, outs, cb_dropped, dropped, (t_done - t0) * 1000);
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

static void t_thread(void) {
    const int W = 640, H = 360, N = 30;
    printf("### callback thread (640x360, %d frames at 30 fps)\n", N);
    uint64_t main_tid; pthread_threadid_np(NULL, &main_tid);
    printf("    submitting thread id=%llu qos=0x%x\n", main_tid, (unsigned)qos_class_self());
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 16);
    for (int k = 0; k < NENC; k++) @autoreleasepool {
        Collector c; collector_init(&c, false); OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base(), @[ @[(id)kVTCompressionPropertyKey_RealTime, @YES], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), &c, &st, &nf, false);
        static Timeline tl; memset(&tl, 0, sizeof tl);
        submit(s, &c, &ring, 0, N, 30, &tl, now_s());
        int before = collector_count(&c);
        VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        uint64_t tids[64]; int ntid = 0; int on_caller = 0, on_caller_during_complete = 0, async_flag = 0; char name0[64] = ""; int qos0 = 0;
        for (int i = 0; i < c.count; i++) { OutRec *r = &c.recs[i]; bool found = false; for (int j = 0; j < ntid; j++) if (tids[j] == r->thread_id) found = true; if (!found && ntid < 64) tids[ntid++] = r->thread_id;
            if (r->thread_id == main_tid) { on_caller++; if (i >= before) on_caller_during_complete++; } if (r->flags & kVTEncodeInfo_Asynchronous) async_flag++; if (i == 0) { strlcpy(name0, r->thread_name, sizeof name0); qos0 = r->qos; } }
        // interleaving: was every callback finished before the next began? (collector records are appended under a mutex after an optional sleep)
        bool ordered = true; for (int i = 1; i < c.count; i++) if (c.recs[i].t_out < c.recs[i - 1].t_out) ordered = false;
        printf("thread %-8s callbacks=%d on %d distinct thread(s); on the submitting thread=%d (of which during CompleteFrames=%d); first callback thread name=\"%s\" qos=0x%x; callbacks with Asynchronous info flag=%d; timestamps non-decreasing=%d\n",
               ENCS[k].name, c.count, ntid, on_caller, on_caller_during_complete, name0, qos0, async_flag, ordered);
        close_session(s); collector_free(&c);
    }
    ring_free(&ring);
}

// Does CompleteFrames wait for the output callbacks to RETURN, or only for the frames to be handed to them?
static void t_flushrace(int N, int only) {
    const int W = 1920, H = 1080;
    printf("### flush race: 1080p, %d frames unpaced, callback sleeps 20 ms; count outputs right after CompleteFrames returns and again 600 ms later\n", N);
    FrameRing ring = ring_make(W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, true, 12);
    for (int k = 0; k < NENC; k++) for (int rt = 0; rt < 2; rt++) for (int rep = 0; rep < 3; rep++) @autoreleasepool {
        if (only >= 0 && k != only) continue;
        Collector *c = calloc(1, sizeof(Collector)); collector_init(c, false); c->block_s = 0.020; OSStatus st; int nf;
        VTCompressionSessionRef s = open_session(W, H, ENCS[k].codec, spec_for(ENCS[k]), nil, with(base(), @[ @[(id)kVTCompressionPropertyKey_RealTime, rt ? @YES : @NO], @[(id)kVTCompressionPropertyKey_AllowFrameReordering, @NO] ]), c, &st, &nf, false);
        if (!s) continue;
        static Timeline tl; memset(&tl, 0, sizeof tl);
        submit(s, c, &ring, 0, N, 0, &tl, now_s());
        OSStatus r = VTCompressionSessionCompleteFrames(s, kCMTimeInvalid);
        int n_at_return = collector_count(c);
        usleep(600000);
        int n_later = collector_count(c);
        int nerr = 0, ndrop = 0, encerr = 0; for (int i = 0; i < c->count; i++) { if (c->recs[i].status != noErr) nerr++; if (c->recs[i].flags & kVTEncodeInfo_FrameDropped) ndrop++; }
        for (int i = 0; i < N; i++) if (tl.st[i] != noErr) encerr++;
        bool seen[1024] = {0}; for (int i = 0; i < c->count; i++) seen[c->recs[i].src_index] = true;
        NSMutableString *miss = [NSMutableString string]; for (int i = 0; i < N; i++) if (!seen[i]) [miss appendFormat:@"%d ", i];
        printf("flushrace %-8s RealTime=%d rep=%d CompleteFrames=%s callbacks finished when it returned=%d/%d, 600 ms later=%d (callback errors=%d, dropped flags=%d, EncodeFrame errors=%d, source frames with no callback: [%s])\n", ENCS[k].name, rt, rep, vt_err_name(r), n_at_return, N, n_later, nerr, ndrop, encerr, miss.UTF8String);
        close_session(s); collector_free(c); free(c);
    }
    ring_free(&ring);
}

int main(int argc, char **argv) {
    const char *t = argc > 1 ? argv[1] : "all";
    if (!strcmp(t, "latency") || !strcmp(t, "all")) t_latency();
    if (!strcmp(t, "complete") || !strcmp(t, "all")) t_complete();
    if (!strcmp(t, "burst") || !strcmp(t, "all")) t_burst();
    if (!strcmp(t, "overload") || !strcmp(t, "all")) t_overload();
    if (!strcmp(t, "thread") || !strcmp(t, "all")) t_thread();
    if (!strcmp(t, "flushrace") || !strcmp(t, "all")) t_flushrace(argc > 2 ? atoi(argv[2]) : 40, argc > 3 ? atoi(argv[3]) : -1); // flushrace [frames] [encoder index 0..5]
    return 0;
}
