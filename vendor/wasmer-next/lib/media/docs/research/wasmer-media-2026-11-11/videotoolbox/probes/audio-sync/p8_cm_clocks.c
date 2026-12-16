// p8_cm_clocks.c - CoreMedia clocks and timebases as a host would use them.
//  1. CMClockGetHostTimeClock vs mach_absolute_time: units, exactness of the conversions.
//  2. CMAudioClockCreate (iOS-only per header): is the symbol even exported on macOS?
//     CMAudioDeviceClockCreate / ...FromAudioDeviceID (the macOS API): creation, which device,
//     relative rate against host time while the device is idle and while an AUHAL renders
//     SILENCE on the built-in device.
//  3. CMTimebase: "media time T happens at host time H" with CMTimebaseSetRateAndAnchorTime,
//     read back with CMSyncConvertTime, at rate 1 and 2, on the host clock and on the audio
//     device clock.
//  4. CMTimebaseAddTimerDispatchSource: how late a timer set for a media time fires.
// No audio is played (the only render callback writes zeros).
#include <AudioToolbox/AudioToolbox.h>
#include <CoreAudio/CoreAudio.h>
#include <CoreMedia/CMAudioDeviceClock.h>
#include <CoreMedia/CoreMedia.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <stdio.h>
#include <unistd.h>

static mach_timebase_info_data_t tb;
static double ticks_to_s(uint64_t t) { return (double)t * tb.numer / tb.denom / 1e9; }
static double host_now_s(void) { return ticks_to_s(mach_absolute_time()); }
static void pt(const char *label, CMTime t) { printf("%s{value=%lld timescale=%d flags=0x%x => %.9f s}", label, t.value, t.timescale, (unsigned)t.flags, CMTimeGetSeconds(t)); }

static OSStatus silence(void *ref, AudioUnitRenderActionFlags *f, const AudioTimeStamp *ts, UInt32 bus, UInt32 n, AudioBufferList *io) {
    (void)ref; (void)ts; (void)bus; (void)n; for (UInt32 b = 0; b < io->mNumberBuffers; b++) memset(io->mBuffers[b].mData, 0, io->mBuffers[b].mDataByteSize);
    *f |= kAudioUnitRenderAction_OutputIsSilence; return noErr; }

static AudioObjectID find_builtin_output(void) {
    AudioObjectPropertyAddress a = {kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain}; AudioObjectID all[128]; UInt32 sz = sizeof all;
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, 0, NULL, &sz, all)) return 0;
    for (UInt32 i = 0; i < sz / sizeof all[0]; i++) { UInt8 buf[2048]; UInt32 s2 = sizeof buf; AudioObjectPropertyAddress c = {kAudioDevicePropertyStreamConfiguration, kAudioObjectPropertyScopeOutput, kAudioObjectPropertyElementMain};
        if (AudioObjectGetPropertyData(all[i], &c, 0, NULL, &s2, buf)) continue; AudioBufferList *l = (AudioBufferList *)buf; UInt32 ch = 0; for (UInt32 k = 0; k < l->mNumberBuffers; k++) ch += l->mBuffers[k].mNumberChannels; if (!ch) continue;
        UInt32 tr = 0; s2 = sizeof tr; AudioObjectPropertyAddress t = {kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain}; AudioObjectGetPropertyData(all[i], &t, 0, NULL, &s2, &tr);
        if (tr == kAudioDeviceTransportTypeBuiltIn) return all[i]; }
    return 0;
}

static void clock_report(const char *label, CMClockRef c) {
    CMClockRef host = CMClockGetHostTimeClock();
    Float64 rate = 0; CMTime a1, a2; OSStatus st = CMSyncGetRelativeRateAndAnchorTime(c, host, &rate, &a1, &a2);
    CMTime ct, rt; OSStatus st2 = CMClockGetAnchorTime(c, &ct, &rt);
    CMTime now = CMClockGetTime(c), hnow = CMClockGetTime(host);
    printf("  %-34s time=%.6f s (timescale %d) ; host=%.6f ; CMSyncGetRelativeRate(clock, host)=%.9f (status %d) ; CMClockGetAnchorTime status=%d clock=%.6f ref=%.6f ; MightDrift=%d\n", label, CMTimeGetSeconds(now), now.timescale, CMTimeGetSeconds(hnow), rate, (int)st, (int)st2, CMTimeGetSeconds(ct), CMTimeGetSeconds(rt), (int)CMClockMightDrift(c, host));
}

int main(void) {
    mach_timebase_info(&tb);
    CMClockRef host = CMClockGetHostTimeClock();
    printf("[1] host time clock\n");
    uint64_t m0 = mach_absolute_time(); CMTime t = CMClockGetTime(host); uint64_t m1 = mach_absolute_time();
    pt("  CMClockGetTime(host) = ", t); printf("\n  mach_absolute_time before/after: %llu / %llu ticks (%.9f / %.9f s)\n", m0, m1, ticks_to_s(m0), ticks_to_s(m1));
    uint64_t back = CMClockConvertHostTimeToSystemUnits(t); printf("  CMClockConvertHostTimeToSystemUnits(that CMTime) = %llu ticks ; within [before, after]: %s\n", back, (back >= m0 && back <= m1) ? "yes" : "NO");
    CMTime mk = CMClockMakeHostTimeFromSystemUnits(m0); pt("  CMClockMakeHostTimeFromSystemUnits(before) = ", mk); printf(" ; back to ticks = %llu (diff %lld)\n", CMClockConvertHostTimeToSystemUnits(mk), (long long)(CMClockConvertHostTimeToSystemUnits(mk) - m0));
    long long worst = 0; for (uint64_t x = m0; x < m0 + 100000; x += 7) { long long d = (long long)(CMClockConvertHostTimeToSystemUnits(CMClockMakeHostTimeFromSystemUnits(x)) - x); if (d < 0) d = -d; if (d > worst) worst = d; }
    printf("  worst |ticks -> CMTime -> ticks| error over 14286 consecutive tick values = %lld tick(s) (1 tick = %.3f ns)\n", worst, (double)tb.numer / tb.denom);

    printf("\n[2] audio clocks\n");
    printf("  dlsym(\"CMAudioClockCreate\") = %p (header: API_UNAVAILABLE(macos)) ; dlsym(\"CMAudioDeviceClockCreate\") = %p\n", dlsym(RTLD_DEFAULT, "CMAudioClockCreate"), dlsym(RTLD_DEFAULT, "CMAudioDeviceClockCreate"));
    CMClockRef defClock = NULL; OSStatus st = CMAudioDeviceClockCreate(NULL, NULL, &defClock); printf("  CMAudioDeviceClockCreate(NULL uid = default device) = %d\n", (int)st);
    if (defClock) { AudioDeviceID id = 0; Boolean tracking = 0; CFStringRef uid = NULL; st = CMAudioDeviceClockGetAudioDevice(defClock, &uid, &id, &tracking); printf("  CMAudioDeviceClockGetAudioDevice: status=%d deviceID=%u uid=%s trackingDefault=%d\n", (int)st, (unsigned)id, uid ? "(non-NULL)" : "NULL", (int)tracking); }
    AudioObjectID builtin = find_builtin_output(); CMClockRef biClock = NULL;
    if (builtin) { st = CMAudioDeviceClockCreateFromAudioDeviceID(NULL, builtin, &biClock); printf("  CMAudioDeviceClockCreateFromAudioDeviceID(built-in id %u) = %d\n", (unsigned)builtin, (int)st); }
    printf("  -- before this probe starts any IO:\n");
    if (defClock) clock_report("default-device clock", defClock);
    if (biClock) clock_report("built-in-device clock", biClock);

    AudioUnit au = NULL;
    if (builtin) { AudioComponentDescription d = {kAudioUnitType_Output, kAudioUnitSubType_HALOutput, kAudioUnitManufacturer_Apple, 0, 0};
        AudioComponentInstanceNew(AudioComponentFindNext(NULL, &d), &au); AudioUnitSetProperty(au, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &builtin, sizeof builtin);
        AURenderCallbackStruct cb = {silence, NULL}; AudioUnitSetProperty(au, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, sizeof cb);
        st = AudioUnitInitialize(au); OSStatus s2 = AudioOutputUnitStart(au); printf("  -- AUHAL rendering silence on the built-in device (init %d, start %d):\n", (int)st, (int)s2);
        for (int i = 0; i < 6; i++) { usleep(500 * 1000); Float64 actual = 0; UInt32 sz = sizeof actual; AudioObjectPropertyAddress a = {kAudioDevicePropertyActualSampleRate, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain}; AudioObjectGetPropertyData(builtin, &a, 0, NULL, &sz, &actual);
            char lb[64]; snprintf(lb, sizeof lb, "built-in clock @%.1fs (actual %.3f Hz)", 0.5 * (i + 1), actual); clock_report(lb, biClock); }
    }

    printf("\n[3] timebases\n");
    CMTimebaseRef tbh = NULL; st = CMTimebaseCreateWithSourceClock(NULL, host, &tbh); printf("  CMTimebaseCreateWithSourceClock(host) = %d ; initial rate=%.1f time=%.3f\n", (int)st, CMTimebaseGetRate(tbh), CMTimeGetSeconds(CMTimebaseGetTime(tbh)));
    CMTime H = CMTimeAdd(CMClockGetTime(host), CMTimeMake(500, 1000)); CMTime T = CMTimeMake(100, 1);
    st = CMTimebaseSetRateAndAnchorTime(tbh, 1.0, T, H); double set_at = host_now_s();
    printf("  CMTimebaseSetRateAndAnchorTime(rate 1, media T=100 s, host H=now+0.5 s) = %d\n", (int)st);
    printf("    immediately after: timebase time=%.6f (T - 0.5 = 99.5 expected if it extrapolates backwards) rate=%.1f\n", CMTimeGetSeconds(CMTimebaseGetTime(tbh)), CMTimebaseGetRate(tbh));
    CMTime q = CMTimeMake(101, 1); CMTime qh = CMSyncConvertTime(q, tbh, host); printf("    CMSyncConvertTime(media 101 s, timebase -> host) = %.6f s host = H + %.6f s (expected +1.0)\n", CMTimeGetSeconds(qh), CMTimeGetSeconds(CMTimeSubtract(qh, H)));
    CMTime qm = CMSyncConvertTime(CMTimeAdd(H, CMTimeMake(250, 1000)), host, tbh); printf("    CMSyncConvertTime(host H+0.25 s, host -> timebase) = %.6f s media (expected 100.25)\n", CMTimeGetSeconds(qm));
    usleep(700 * 1000); printf("    after %.3f s: timebase time=%.6f\n", host_now_s() - set_at, CMTimeGetSeconds(CMTimebaseGetTime(tbh)));
    CMTimebaseSetRate(tbh, 2.0); CMTime at2 = CMTimebaseGetTime(tbh); CMTime h2 = CMClockGetTime(host);
    CMTime q2 = CMSyncConvertTime(CMTimeAdd(at2, CMTimeMake(1, 1)), tbh, host); printf("    rate set to 2.0: media (now+1 s) maps to host now + %.6f s (expected ~0.5) ; CMTimebaseGetEffectiveRate=%.3f\n", CMTimeGetSeconds(CMTimeSubtract(q2, h2)), CMTimebaseGetEffectiveRate(tbh));
    CMTimebaseSetRate(tbh, 0.0); CMTime q3 = CMSyncConvertTime(CMTimeAdd(CMTimebaseGetTime(tbh), CMTimeMake(1, 1)), tbh, host); pt("    rate 0: CMSyncConvertTime(media now+1 s -> host) = ", q3); printf("\n");

    if (biClock) { CMTimebaseRef tba = NULL; st = CMTimebaseCreateWithSourceClock(NULL, biClock, &tba); printf("  CMTimebaseCreateWithSourceClock(built-in audio device clock) = %d\n", (int)st);
        CMTime A = CMClockGetTime(biClock); st = CMTimebaseSetRateAndAnchorTime(tba, 1.0, CMTimeMake(0, 48000), CMTimeAdd(A, CMTimeMake(200, 1000)));
        printf("    anchor media 0 at audio-clock now+0.2 s: status %d\n", (int)st);
        for (int i = 0; i < 3; i++) { usleep(400 * 1000); CMTime mt = CMTimebaseGetTime(tba); CMTime asHost = CMSyncConvertTime(CMTimeMake(48000 * 5, 48000), tba, host); CMTime hn = CMClockGetTime(host);
            printf("    media time=%.6f s ; media 5.0 s maps to host now + %.6f s ; CMSyncGetRelativeRate(timebase, host)=%.9f\n", CMTimeGetSeconds(mt), CMTimeGetSeconds(CMTimeSubtract(asHost, hn)), CMSyncGetRelativeRate(tba, host)); }
        CFRelease(tba); }

    printf("\n[4] CMTimebaseAddTimerDispatchSource (timer on a media timeline)\n");
    for (int pass = 0; pass < 4; pass++) { double rate = (pass & 1) ? 2.0 : 1.0; int strict = pass >= 2; CMTimebaseRef tbt = NULL; CMTimebaseCreateWithSourceClock(NULL, host, &tbt);
        dispatch_queue_t qd = dispatch_queue_create("probe.timer", strict ? dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0) : DISPATCH_QUEUE_SERIAL); dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block double worstLate = -1e9, sumLate = 0; __block int fired = 0; __block double nextHost = 0; __block int idx = 0;
        dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, strict ? DISPATCH_TIMER_STRICT : 0, qd);
        double startHost = host_now_s() + 0.05; CMTimebaseSetRateAndAnchorTime(tbt, rate, kCMTimeZero, CMClockMakeHostTimeFromSystemUnits((uint64_t)(startHost * 1e9 * tb.denom / tb.numer)));
        const double frameDur = 1.0 / 60.0; // media seconds per frame
        dispatch_source_set_event_handler(timer, ^{ double now = host_now_s(); double late = (now - nextHost) * 1000.0; if (late > worstLate) worstLate = late; sumLate += late; fired++;
            idx++; if (idx >= 60) { dispatch_semaphore_signal(sem); return; }
            nextHost = startHost + idx * frameDur / rate; CMTimebaseSetTimerDispatchSourceNextFireTime(tbt, timer, CMTimeMakeWithSeconds(idx * frameDur, 90000), 0); });
        OSStatus a = CMTimebaseAddTimerDispatchSource(tbt, timer); dispatch_resume(timer);
        nextHost = startHost; OSStatus b = CMTimebaseSetTimerDispatchSourceNextFireTime(tbt, timer, kCMTimeZero, 0);
        long r = dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        printf("  rate %.1f %s: add=%d setNext=%d ; %d firings at 60 media-fps ; lateness vs the host time computed from the anchor: mean=%.3f ms worst=%.3f ms%s\n", rate, strict ? "DISPATCH_TIMER_STRICT + user-interactive queue" : "default timer flags, default queue", (int)a, (int)b, fired, sumLate / (fired ? fired : 1), worstLate, r ? " (TIMED OUT)" : "");
        CMTimebaseRemoveTimerDispatchSource(tbt, timer); dispatch_source_cancel(timer); CFRelease(tbt); }

    if (au) { AudioOutputUnitStop(au); AudioUnitUninitialize(au); AudioComponentInstanceDispose(au); }
    return 0;
}
