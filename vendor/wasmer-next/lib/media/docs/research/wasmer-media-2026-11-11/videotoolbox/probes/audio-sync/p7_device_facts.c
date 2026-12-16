// p7_device_facts.c - output device facts and host-clock relations, WITHOUT audible output.
//  A. default output device: name, transport, rates, channels, buffer frame size + range,
//     device latency, safety offset, stream latency, and their sum.
//  B. host clocks: mach_timebase_info, AudioGetHostClockFrequency, and paired samples of
//     mach_absolute_time / CLOCK_UPTIME_RAW / CLOCK_MONOTONIC / CLOCK_MONOTONIC_RAW /
//     mach_continuous_time, twice ~2.5 s apart, to see offsets and drift.
//     Done for the default output device AND for every built-in ('bltn') output device.
//     Device names/UIDs are printed only with --names (they can contain personal names).
//  C. an AUHAL ('ahal') output unit: created, client format set to 48 kHz f32 stereo,
//     initialized; then started for ~1.5 s with a render callback that writes ZEROS and sets
//     kAudioUnitRenderAction_OutputIsSilence. The callback only records timestamps.
//     Reports how AudioTimeStamp.mHostTime relates to "now" and to mSampleTime.
#include <AudioToolbox/AudioToolbox.h>
#include <CoreAudio/CoreAudio.h>
#include <CoreAudio/HostTime.h>
#include <mach/mach_time.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static const char *fcc(UInt32 v, char *b) { b[0] = (char)(v >> 24); b[1] = (char)(v >> 16); b[2] = (char)(v >> 8); b[3] = (char)v; b[4] = 0;
    for (int i = 0; i < 4; i++) if (b[i] < 32 || b[i] > 126) { snprintf(b, 16, "%d", (int)v); break; } return b; }
static const char *err(OSStatus s) { static char b[4][16]; static int k; if (!s) return "ok"; return fcc((UInt32)s, b[k++ & 3]); }

static OSStatus getp(AudioObjectID o, UInt32 sel, UInt32 scope, void *out, UInt32 *size) {
    AudioObjectPropertyAddress a = {sel, scope, kAudioObjectPropertyElementMain}; return AudioObjectGetPropertyData(o, &a, 0, NULL, size, out); }
static UInt32 get_u32(AudioObjectID o, UInt32 sel, UInt32 scope, OSStatus *st) { UInt32 v = 0, sz = sizeof v; OSStatus s = getp(o, sel, scope, &v, &sz); if (st) *st = s; return v; }
static void get_str(AudioObjectID o, UInt32 sel, char *buf, size_t n) { CFStringRef s = NULL; UInt32 sz = sizeof s; buf[0] = 0;
    if (!getp(o, sel, kAudioObjectPropertyScopeGlobal, &s, &sz) && s) { CFStringGetCString(s, buf, (CFIndex)n, kCFStringEncodingUTF8); CFRelease(s); } }

// ---- render callback record (preallocated, no allocation / locks / printf on the IO thread)
typedef struct { UInt64 hostTime; UInt64 nowMach; Float64 sampleTime; Float64 rateScalar; UInt32 flags; UInt32 frames; UInt32 actionFlagsIn; UInt32 bufBytes; } Rec;
#define MAXREC 4096
static Rec g_rec[MAXREC]; static _Atomic int g_n; static int g_stallAt = -1; static _Atomic int g_overloads;
static OSStatus overload_listener(AudioObjectID o, UInt32 n, const AudioObjectPropertyAddress *a, void *ud) { (void)o; (void)n; (void)a; (void)ud; atomic_fetch_add(&g_overloads, 1); return noErr; }

static OSStatus render(void *ref, AudioUnitRenderActionFlags *ioFlags, const AudioTimeStamp *ts, UInt32 bus, UInt32 frames, AudioBufferList *io) {
    (void)ref; (void)bus; UInt64 now = mach_absolute_time();
    for (UInt32 b = 0; b < io->mNumberBuffers; b++) memset(io->mBuffers[b].mData, 0, io->mBuffers[b].mDataByteSize);
    int i = atomic_load(&g_n);
    if (i < MAXREC) { Rec *r = &g_rec[i]; r->hostTime = ts->mHostTime; r->nowMach = now; r->sampleTime = ts->mSampleTime; r->rateScalar = ts->mRateScalar; r->flags = ts->mFlags;
        r->frames = frames; r->actionFlagsIn = *ioFlags; r->bufBytes = io->mBuffers[0].mDataByteSize; atomic_store(&g_n, i + 1); }
    *ioFlags |= kAudioUnitRenderAction_OutputIsSilence;
    if (i == g_stallAt) usleep(30000); // deliberate one-off overload (test only; the buffer is already silent)
    return noErr;
}

typedef struct { UInt64 mach, uptimeRaw, mono, monoRaw, cont; } ClockSample;
static ClockSample sample_clocks(void) { ClockSample best = {0}; UInt64 bestSpan = ~0ull;
    for (int i = 0; i < 200; i++) { ClockSample s; UInt64 a = mach_absolute_time(); s.uptimeRaw = clock_gettime_nsec_np(CLOCK_UPTIME_RAW); s.mono = clock_gettime_nsec_np(CLOCK_MONOTONIC);
        s.monoRaw = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW); s.cont = mach_continuous_time(); UInt64 b = mach_absolute_time(); s.mach = a + (b - a) / 2;
        if (b - a < bestSpan) { bestSpan = b - a; best = s; } }
    return best; }

static mach_timebase_info_data_t tb;
static int g_names;

typedef struct { Float64 nominal; UInt32 bufFrames, sum, devLat, safety, streamLat; } DevFacts;

static DevFacts report_device(AudioObjectID dev, const char *label) {
    char b1[16]; OSStatus st, st2; UInt32 sz; DevFacts f = {0};
    char name[256], uid[256], manu[256]; get_str(dev, kAudioObjectPropertyName, name, sizeof name); get_str(dev, kAudioDevicePropertyDeviceUID, uid, sizeof uid); get_str(dev, kAudioObjectPropertyManufacturer, manu, sizeof manu);
    UInt32 transport = get_u32(dev, kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal, NULL);
    printf("[A] %s: AudioObjectID=%u transport='%s' manufacturer='%s'", label, (unsigned)dev, fcc(transport, b1), manu);
    if (g_names) printf(" name='%s' uid='%s'", name, uid); else printf(" (name/uid hidden; pass --names)");
    printf("\n");
    Float64 nominal = 0, actual = 0; sz = sizeof nominal; st = getp(dev, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, &nominal, &sz);
    sz = sizeof actual; st2 = getp(dev, kAudioDevicePropertyActualSampleRate, kAudioObjectPropertyScopeGlobal, &actual, &sz);
    printf("  kAudioDevicePropertyNominalSampleRate=%.1f (%s)  kAudioDevicePropertyActualSampleRate=%.4f (%s)\n", nominal, err(st), actual, err(st2));
    AudioValueRange rates[64]; sz = sizeof rates; st = getp(dev, kAudioDevicePropertyAvailableNominalSampleRates, kAudioObjectPropertyScopeGlobal, rates, &sz);
    printf("  kAudioDevicePropertyAvailableNominalSampleRates (%s):", err(st)); for (UInt32 i = 0; !st && i < sz / sizeof rates[0]; i++) { if (rates[i].mMinimum == rates[i].mMaximum) printf(" %.0f", rates[i].mMinimum); else printf(" %.0f-%.0f", rates[i].mMinimum, rates[i].mMaximum); } printf("\n");
    UInt8 cfgbuf[2048]; sz = sizeof cfgbuf; st = getp(dev, kAudioDevicePropertyStreamConfiguration, kAudioObjectPropertyScopeOutput, cfgbuf, &sz);
    AudioBufferList *cfg = (AudioBufferList *)cfgbuf; UInt32 chTotal = 0; for (UInt32 i = 0; !st && i < cfg->mNumberBuffers; i++) chTotal += cfg->mBuffers[i].mNumberChannels;
    printf("  kAudioDevicePropertyStreamConfiguration(output): %s buffers=%u total channels=%u\n", err(st), st ? 0 : (unsigned)cfg->mNumberBuffers, (unsigned)chTotal);
    UInt32 bufFrames = get_u32(dev, kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal, &st);
    AudioValueRange range = {0}; sz = sizeof range; st2 = getp(dev, kAudioDevicePropertyBufferFrameSizeRange, kAudioObjectPropertyScopeGlobal, &range, &sz);
    printf("  kAudioDevicePropertyBufferFrameSize=%u (%s)  kAudioDevicePropertyBufferFrameSizeRange=[%.0f, %.0f] (%s)  => %.3f ms now, range %.3f..%.3f ms\n", (unsigned)bufFrames, err(st), range.mMinimum, range.mMaximum, err(st2), 1000.0 * bufFrames / nominal, 1000.0 * range.mMinimum / nominal, 1000.0 * range.mMaximum / nominal);
    UInt32 devLat = get_u32(dev, kAudioDevicePropertyLatency, kAudioObjectPropertyScopeOutput, &st);
    UInt32 safety = get_u32(dev, kAudioDevicePropertySafetyOffset, kAudioObjectPropertyScopeOutput, &st2);
    printf("  kAudioDevicePropertyLatency(output)=%u frames (%s)  kAudioDevicePropertySafetyOffset(output)=%u frames (%s)\n", (unsigned)devLat, err(st), (unsigned)safety, err(st2));
    AudioObjectID streams[16]; sz = sizeof streams; st = getp(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, streams, &sz); UInt32 nStreams = st ? 0 : sz / sizeof streams[0]; UInt32 streamLat = 0;
    for (UInt32 i = 0; i < nStreams; i++) { UInt32 l = get_u32(streams[i], kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal, &st); if (i == 0) streamLat = l;
        AudioStreamBasicDescription v = {0}, p = {0}; sz = sizeof v; getp(streams[i], kAudioStreamPropertyVirtualFormat, kAudioObjectPropertyScopeGlobal, &v, &sz); sz = sizeof p; getp(streams[i], kAudioStreamPropertyPhysicalFormat, kAudioObjectPropertyScopeGlobal, &p, &sz);
        printf("  output stream %u: kAudioStreamPropertyLatency=%u frames (%s); virtual format %.0f Hz %uch %u-bit flags=0x%x; physical format %.0f Hz %uch %u-bit flags=0x%x\n", (unsigned)i, (unsigned)l, err(st),
               v.mSampleRate, (unsigned)v.mChannelsPerFrame, (unsigned)v.mBitsPerChannel, (unsigned)v.mFormatFlags, p.mSampleRate, (unsigned)p.mChannelsPerFrame, (unsigned)p.mBitsPerChannel, (unsigned)p.mFormatFlags); }
    UInt32 sum = devLat + safety + streamLat;
    printf("  SUM device latency + safety offset + stream latency = %u frames = %.3f ms; + one IO buffer (%u) = %u frames = %.3f ms at %.0f Hz\n", (unsigned)sum, 1000.0 * sum / nominal, (unsigned)bufFrames, (unsigned)(sum + bufFrames), 1000.0 * (sum + bufFrames) / nominal, nominal);
    UInt32 running = get_u32(dev, kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioObjectPropertyScopeGlobal, &st);
    printf("  kAudioDevicePropertyDeviceIsRunningSomewhere=%u (%s)\n", (unsigned)running, err(st));
    f.nominal = nominal; f.bufFrames = bufFrames; f.sum = sum; f.devLat = devLat; f.safety = safety; f.streamLat = streamLat; return f;
}

static void run_auhal(AudioObjectID dev, DevFacts f, Float64 clientRate, const char *label, int stallAt) {
    OSStatus st; UInt32 sz; Float64 nominal = f.nominal; UInt32 bufFrames = f.bufFrames; atomic_store(&g_n, 0); atomic_store(&g_overloads, 0); g_stallAt = stallAt;
    AudioObjectPropertyAddress ovl = {kAudioDeviceProcessorOverload, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain}; AudioObjectAddPropertyListener(dev, &ovl, overload_listener, NULL);
    printf("\n[C] AUHAL on %s, client format %.0f Hz f32 stereo, rendering silence\n", label, clientRate);
    AudioComponentDescription d = {kAudioUnitType_Output, kAudioUnitSubType_HALOutput, kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent comp = AudioComponentFindNext(NULL, &d); AudioUnit au = NULL; st = AudioComponentInstanceNew(comp, &au); printf("  AudioComponentInstanceNew('ahal') = %s\n", err(st)); if (st) return;
    st = AudioUnitSetProperty(au, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &dev, sizeof dev); printf("  set kAudioOutputUnitProperty_CurrentDevice = %s\n", err(st));
    AudioStreamBasicDescription devFmt = {0}; sz = sizeof devFmt; st = AudioUnitGetProperty(au, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 0, &devFmt, &sz);
    printf("  device-side format (output scope, bus 0): %s %.0f Hz %uch %u-bit flags=0x%x\n", err(st), devFmt.mSampleRate, (unsigned)devFmt.mChannelsPerFrame, (unsigned)devFmt.mBitsPerChannel, (unsigned)devFmt.mFormatFlags);
    AudioStreamBasicDescription cf = {0}; cf.mFormatID = kAudioFormatLinearPCM; cf.mSampleRate = clientRate; cf.mChannelsPerFrame = 2; cf.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked; cf.mBitsPerChannel = 32; cf.mBytesPerFrame = 8; cf.mBytesPerPacket = 8; cf.mFramesPerPacket = 1;
    st = AudioUnitSetProperty(au, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &cf, sizeof cf); printf("  set client format (input scope, bus 0) %.0f Hz (device is at %.0f): %s\n", clientRate, nominal, err(st));
    AURenderCallbackStruct cb = {render, NULL}; st = AudioUnitSetProperty(au, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, sizeof cb); printf("  set render callback = %s\n", err(st));
    st = AudioUnitInitialize(au); printf("  AudioUnitInitialize = %s\n", err(st)); if (st) { AudioComponentInstanceDispose(au); return; }
    Float64 auLat = -1; sz = sizeof auLat; st = AudioUnitGetProperty(au, kAudioUnitProperty_Latency, kAudioUnitScope_Global, 0, &auLat, &sz); printf("  kAudioUnitProperty_Latency = %.6f s (%s)\n", auLat, err(st));
    UInt32 maxSlice = 0; sz = sizeof maxSlice; st = AudioUnitGetProperty(au, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0, &maxSlice, &sz); printf("  kAudioUnitProperty_MaximumFramesPerSlice = %u (%s)\n", (unsigned)maxSlice, err(st));
    UInt32 auBuf = 0; sz = sizeof auBuf; st = AudioUnitGetProperty(au, kAudioDevicePropertyBufferFrameSize, kAudioUnitScope_Global, 0, &auBuf, &sz); printf("  kAudioDevicePropertyBufferFrameSize via the unit = %u (%s)\n", (unsigned)auBuf, err(st));
    UInt64 startCall = mach_absolute_time(); st = AudioOutputUnitStart(au); UInt64 startRet = mach_absolute_time(); printf("  AudioOutputUnitStart = %s (call took %.3f ms)\n", err(st), (startRet - startCall) * (double)tb.numer / tb.denom / 1e6);
    usleep(1200 * 1000);
    AudioTimeStamp cur = {0}; OSStatus ct = AudioDeviceGetCurrentTime(dev, &cur); UInt64 curNow = mach_absolute_time();
    Float64 actualRunning = 0; sz = sizeof actualRunning; getp(dev, kAudioDevicePropertyActualSampleRate, kAudioObjectPropertyScopeGlobal, &actualRunning, &sz);
    UInt32 devLatRun = get_u32(dev, kAudioDevicePropertyLatency, kAudioObjectPropertyScopeOutput, NULL), safRun = get_u32(dev, kAudioDevicePropertySafetyOffset, kAudioObjectPropertyScopeOutput, NULL);
    st = AudioOutputUnitStop(au); printf("  AudioOutputUnitStop = %s\n", err(st));
    AudioUnitUninitialize(au); AudioComponentInstanceDispose(au); AudioObjectRemovePropertyListener(dev, &ovl, overload_listener, NULL);
    int n = atomic_load(&g_n); printf("  render callbacks recorded: %d\n", n);
    if (n > 4) {
        double tick = (double)tb.numer / tb.denom; // ns per tick
        printf("  first callback arrived %.3f ms after AudioOutputUnitStart was called\n", (g_rec[0].nowMach - startCall) * tick / 1e6);
        printf("  first 4 callbacks:\n");
        for (int i = 0; i < 4 && i < n; i++) printf("    #%d inNumberFrames=%u mFlags=0x%x mSampleTime=%.1f mRateScalar=%.9f (mHostTime - now)=%.3f ms ioActionFlags=0x%x bufBytes=%u\n", i, (unsigned)g_rec[i].frames, (unsigned)g_rec[i].flags, g_rec[i].sampleTime, g_rec[i].rateScalar, ((double)g_rec[i].hostTime - (double)g_rec[i].nowMach) * tick / 1e6, (unsigned)g_rec[i].actionFlagsIn, (unsigned)g_rec[i].bufBytes);
        double minL = 1e9, maxL = -1e9, sumL = 0; UInt32 minF = ~0u, maxF = 0; double maxJit = 0; int k = 0;
        for (int i = 2; i < n; i++) { double lead = ((double)g_rec[i].hostTime - (double)g_rec[i].nowMach) * tick / 1e6; if (lead < minL) minL = lead; if (lead > maxL) maxL = lead; sumL += lead; k++;
            if (g_rec[i].frames < minF) minF = g_rec[i].frames; if (g_rec[i].frames > maxF) maxF = g_rec[i].frames;
            double dHost = ((double)g_rec[i].hostTime - (double)g_rec[i - 1].hostTime) * tick / 1e9; double dSamp = (g_rec[i].sampleTime - g_rec[i - 1].sampleTime) / clientRate; double j = (dHost - dSamp) * 1e6; if (j < 0) j = -j; if (j > maxJit) maxJit = j; }
        printf("  callbacks 2..%d: inNumberFrames min=%u max=%u ; (mHostTime - mach_absolute_time at callback entry): min=%.3f mean=%.3f max=%.3f ms\n", n - 1, (unsigned)minF, (unsigned)maxF, minL, sumL / k, maxL);
        printf("  max |delta mHostTime - delta mSampleTime/clientRate| between consecutive callbacks = %.3f us\n", maxJit);
        Rec *a = &g_rec[2], *z = &g_rec[n - 1]; double host_s = ((double)z->hostTime - (double)a->hostTime) * tick / 1e9; double samp = z->sampleTime - a->sampleTime;
        printf("  over %.3f s of mHostTime: %.1f client frames => %.4f Hz (nominal %.0f, ratio %.9f); last mRateScalar=%.9f\n", host_s, samp, samp / host_s, clientRate, samp / host_s / clientRate, z->rateScalar);
        printf("  while running: kAudioDevicePropertyActualSampleRate=%.4f Hz, device latency=%u, safety offset=%u frames\n", actualRunning, (unsigned)devLatRun, (unsigned)safRun);
        printf("  AudioDeviceGetCurrentTime while running: %s mFlags=0x%x mSampleTime=%.1f (device frames) mHostTime-now=%.3f ms\n", err(ct), (unsigned)cur.mFlags, cur.mSampleTime, ((double)cur.mHostTime - (double)curNow) * tick / 1e6);
        double expectLead = 1000.0 * (bufFrames + f.safety) / nominal + auLat * 1000.0;
        printf("  COMPARE: one IO buffer %.3f ms + safety offset %.3f ms + unit latency %.3f ms = %.3f ms ; observed mean (mHostTime - now) = %.3f ms\n", 1000.0 * bufFrames / nominal, 1000.0 * f.safety / nominal, auLat * 1000.0, expectLead, sumL / k);
        printf("  device latency %u + stream latency %u frames = %.3f ms are NOT in mHostTime => first frame of a callback is audible about %.3f ms after callback entry\n", (unsigned)f.devLat, (unsigned)f.streamLat, 1000.0 * (f.devLat + f.streamLat) / nominal, sumL / k + 1000.0 * (f.devLat + f.streamLat) / nominal);
        if (stallAt >= 0 && stallAt + 4 < n) { printf("  deliberate 30 ms stall inside callback #%d; kAudioDeviceProcessorOverload notifications received: %d\n", stallAt, atomic_load(&g_overloads));
            for (int i = stallAt - 1; i <= stallAt + 4; i++) printf("    #%d inNumberFrames=%u mSampleTime=%.1f (delta %.1f) mHostTime delta=%.3f ms (mHostTime - now)=%.3f ms mFlags=0x%x\n", i, (unsigned)g_rec[i].frames, g_rec[i].sampleTime, g_rec[i].sampleTime - g_rec[i - 1].sampleTime, ((double)g_rec[i].hostTime - (double)g_rec[i - 1].hostTime) * tick / 1e6, ((double)g_rec[i].hostTime - (double)g_rec[i].nowMach) * tick / 1e6, (unsigned)g_rec[i].flags);
            double lost = 0; for (int i = 1; i < n; i++) lost += (g_rec[i].sampleTime - g_rec[i - 1].sampleTime) - g_rec[i - 1].frames; printf("    sum over the run of (mSampleTime delta - frames rendered in previous callback) = %.1f frames\n", lost); }
    }
}

int main(int argc, char **argv) {
    g_names = argc > 1 && !strcmp(argv[1], "--names");
    mach_timebase_info(&tb);
    AudioObjectID dev = 0; UInt32 sz = sizeof dev; OSStatus st = getp(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal, &dev, &sz);
    printf("kAudioHardwarePropertyDefaultOutputDevice -> %u (%s)\n", (unsigned)dev, err(st));
    DevFacts fd = report_device(dev, "DEFAULT output device");
    AudioObjectID all[128]; sz = sizeof all; st = getp(kAudioObjectSystemObject, kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, all, &sz); UInt32 nAll = st ? 0 : sz / sizeof all[0];
    AudioObjectID builtin = 0; DevFacts fb = {0}; char b1[16];
    printf("\nall devices with output channels:");
    for (UInt32 i = 0; i < nAll; i++) { UInt8 cfgbuf[2048]; UInt32 s2 = sizeof cfgbuf; if (getp(all[i], kAudioDevicePropertyStreamConfiguration, kAudioObjectPropertyScopeOutput, cfgbuf, &s2)) continue;
        AudioBufferList *cfg = (AudioBufferList *)cfgbuf; UInt32 ch = 0; for (UInt32 k = 0; k < cfg->mNumberBuffers; k++) ch += cfg->mBuffers[k].mNumberChannels; if (!ch) continue;
        UInt32 tr = get_u32(all[i], kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal, NULL); printf(" [id=%u transport='%s' out_ch=%u]", (unsigned)all[i], fcc(tr, b1), (unsigned)ch);
        if (tr == kAudioDeviceTransportTypeBuiltIn && !builtin) builtin = all[i]; }
    printf("\n\n");
    if (builtin && builtin != dev) fb = report_device(builtin, "BUILT-IN output device (not the default)"); else if (builtin) { fb = fd; printf("built-in device is the default device\n"); }

    printf("\n[B] host clocks\n  mach_timebase_info numer/denom = %u/%u  => 1 tick = %.6f ns; AudioGetHostClockFrequency() = %.3f Hz; AudioGetHostClockMinimumTimeDelta() = %u ticks\n", tb.numer, tb.denom, (double)tb.numer / tb.denom, AudioGetHostClockFrequency(), (unsigned)AudioGetHostClockMinimumTimeDelta());
    UInt64 t = mach_absolute_time(); UInt64 viaAudio = AudioConvertHostTimeToNanos(t); UInt64 viaTb = (UInt64)((__uint128_t)t * tb.numer / tb.denom);
    printf("  AudioConvertHostTimeToNanos(t)=%llu ; t*numer/denom=%llu ; difference=%lld ns ; AudioConvertNanosToHostTime(roundtrip) - t = %lld ticks\n", viaAudio, viaTb, (long long)(viaAudio - viaTb), (long long)(AudioConvertNanosToHostTime(viaAudio) - t));
    ClockSample c0 = sample_clocks();

    run_auhal(dev, fd, fd.nominal == 48000.0 ? 44100.0 : 48000.0, "DEFAULT device, client rate != device rate", -1);
    run_auhal(dev, fd, fd.nominal, "DEFAULT device, client rate == device rate", -1);
    if (builtin && builtin != dev) {
        run_auhal(builtin, fb, fb.nominal, "BUILT-IN device, client rate == device rate", -1);
        run_auhal(builtin, fb, fb.nominal == 48000.0 ? 44100.0 : 48000.0, "BUILT-IN device, client rate != device rate", -1);
        run_auhal(builtin, fb, fb.nominal, "BUILT-IN device, with one deliberate 30 ms stall in callback #40", 40);
    }

    ClockSample c1 = sample_clocks();
    printf("\n[B, continued] paired clock samples (ns), second sample taken %.3f s after the first\n", (double)(c1.uptimeRaw - c0.uptimeRaw) / 1e9);
    for (int i = 0; i < 2; i++) { ClockSample *c = i ? &c1 : &c0; UInt64 machNs = (UInt64)((__uint128_t)c->mach * tb.numer / tb.denom); UInt64 contNs = (UInt64)((__uint128_t)c->cont * tb.numer / tb.denom);
        printf("  sample %d: mach_absolute_time*tb=%llu CLOCK_UPTIME_RAW=%llu CLOCK_MONOTONIC=%llu CLOCK_MONOTONIC_RAW=%llu mach_continuous_time*tb=%llu\n", i, machNs, c->uptimeRaw, c->mono, c->monoRaw, contNs);
        printf("            UPTIME_RAW - mach*tb = %lld ns ; MONOTONIC - UPTIME_RAW = %lld ns ; MONOTONIC_RAW - UPTIME_RAW = %lld ns ; continuous*tb - MONOTONIC_RAW = %lld ns\n",
               (long long)(c->uptimeRaw - machNs), (long long)(c->mono - c->uptimeRaw), (long long)(c->monoRaw - c->uptimeRaw), (long long)(contNs - c->monoRaw)); }
    long long dMono = (long long)(c1.mono - c0.mono), dUp = (long long)(c1.uptimeRaw - c0.uptimeRaw), dRaw = (long long)(c1.monoRaw - c0.monoRaw);
    printf("  elapsed between samples: CLOCK_UPTIME_RAW %lld ns, CLOCK_MONOTONIC %lld ns (diff %lld ns = %.3f ppm), CLOCK_MONOTONIC_RAW %lld ns (diff %lld ns)\n", dUp, dMono, dMono - dUp, 1e6 * (double)(dMono - dUp) / (double)dUp, dRaw, dRaw - dUp);
    struct timespec res; clock_getres(CLOCK_MONOTONIC, &res); printf("  clock_getres(CLOCK_MONOTONIC) = %ld ns", res.tv_nsec); clock_getres(CLOCK_UPTIME_RAW, &res); printf(" ; clock_getres(CLOCK_UPTIME_RAW) = %ld ns\n", res.tv_nsec);
    return 0;
}
