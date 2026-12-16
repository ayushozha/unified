// p6_prime_reset_perpacket.c - three decoder behaviours a WebCodecs-shaped host depends on:
//  (1) what kAudioConverterPrimeInfo.leadingFrames does on a DECODER for several values,
//  (2) whether the trim is applied again after AudioConverterReset (a seek / WebCodecs reset),
//  (3) packet-at-a-time decoding: one FillComplexBuffer call per packet, with the input proc
//      returning a private "no more data yet" error; how many frames come out per call, and
//      what a final end-of-stream call (proc returns 0 packets + noErr) flushes.
// Encodes 4 s of test signal to AAC-LC and Opus in memory first. Nothing is played.
#include "acutil.h"
#include <math.h>
#define RATE 48000
#define CH 2
static float *g_pcm; static size_t g_frames;
static uint32_t xs = 0x2545f491;
static float noise(void) { xs ^= xs << 13; xs ^= xs >> 17; xs ^= xs << 5; return (float)((int32_t)xs) / 2147483648.0f; }
static long measure_lag(const float *dec, size_t decFrames) {
    const size_t W0 = 24000, WN = 8192; long best = -99999; double bestC = -1e30;
    for (long lag = -2048; lag < 6000; lag++) { if ((long)W0 + lag < 0 || W0 + WN + (size_t)(lag > 0 ? lag : 0) >= decFrames) continue;
        double c = 0, ed = 1e-30; for (size_t i = 0; i < WN; i++) { double d = dec[(W0 + i + lag) * CH]; c += (double)g_pcm[(W0 + i) * CH] * d; ed += d * d; }
        c /= sqrt(ed); if (c > bestC) { bestC = c; best = lag; } }
    return best;
}
static AudioConverterRef make_dec(UInt32 fmt, UInt32 fpp, const void *cookie, UInt32 cl) {
    AudioStreamBasicDescription in = {0}; in.mFormatID = fmt; in.mSampleRate = RATE; in.mChannelsPerFrame = CH; in.mFramesPerPacket = fpp;
    AudioStreamBasicDescription out = ac_pcm(RATE, CH, 1, 32, 0); AudioConverterRef c = NULL;
    if (AudioConverterNew(&in, &out, &c)) return NULL;
    if (cookie) AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, cl, cookie);
    return c;
}

// ---- (3) per-packet source: hands out exactly one packet, then reports "starved"
typedef struct { const AcPacket *p; int given; int eos; AudioStreamPacketDescription d; } OneShot;
#define kStarved 'strv'
static OSStatus oneshot_proc(AudioConverterRef c, UInt32 *ioN, AudioBufferList *io, AudioStreamPacketDescription **outDesc, void *ud) {
    (void)c; OneShot *s = (OneShot *)ud;
    if (s->eos) { *ioN = 0; return noErr; }
    if (s->given) { *ioN = 0; return kStarved; }
    io->mNumberBuffers = 1; io->mBuffers[0].mData = (void *)s->p->data; io->mBuffers[0].mDataByteSize = s->p->size;
    s->d.mStartOffset = 0; s->d.mDataByteSize = s->p->size; s->d.mVariableFramesInPacket = 0; if (outDesc) *outDesc = &s->d;
    *ioN = 1; s->given = 1; return noErr;
}

static void run(UInt32 fmt, const char *name, UInt32 bitrate) {
    AudioStreamBasicDescription in = ac_pcm(RATE, CH, 1, 32, 0), o = {0}; o.mFormatID = fmt; o.mSampleRate = RATE; o.mChannelsPerFrame = CH;
    AudioConverterRef e = NULL; if (AudioConverterNew(&in, &o, &e)) return;
    AudioConverterSetProperty(e, kAudioConverterEncodeBitRate, sizeof bitrate, &bitrate);
    AudioStreamBasicDescription cur; UInt32 sz = sizeof cur; AudioConverterGetProperty(e, kAudioConverterCurrentOutputStreamDescription, &sz, &cur);
    AudioConverterPrimeInfo epi = {0}; sz = sizeof epi; AudioConverterGetProperty(e, kAudioConverterPrimeInfo, &sz, &epi);
    AcEncoded enc; ac_encode_all(e, &in, g_pcm, g_frames, cur.mFramesPerPacket, &enc);
    uint8_t cookie[256]; UInt32 cl = sizeof cookie; AudioConverterGetProperty(e, kAudioConverterCompressionMagicCookie, &cl, cookie); AudioConverterDispose(e);
    UInt32 fpp = cur.mFramesPerPacket; size_t all = enc.n * fpp; AudioStreamBasicDescription out = ac_pcm(RATE, CH, 1, 32, 0);
    printf("\n=== %s: %zu packets x %u frames = %zu; encoder PrimeInfo.leadingFrames=%u ===\n", name, enc.n, (unsigned)fpp, all, (unsigned)epi.leadingFrames);

    printf(" (1) decoder PrimeInfo.leadingFrames sweep:\n");
    long vals[] = {-1, 0, 100, (long)epi.leadingFrames, 1000, 5000};
    for (int i = 0; i < 6; i++) { AudioConverterRef c = make_dec(fmt, fpp, cookie, cl); OSStatus sp = noErr;
        if (vals[i] >= 0) { AudioConverterPrimeInfo pi = {(UInt32)vals[i], 0}; sp = AudioConverterSetProperty(c, kAudioConverterPrimeInfo, sizeof pi, &pi); }
        AudioConverterPrimeInfo rb = {0}; sz = sizeof rb; AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &rb);
        void *pcm = NULL; size_t fr = 0; OSStatus ds = ac_decode_all(c, &out, enc.pk, enc.n, &pcm, &fr, NULL);
        if (vals[i] < 0) printf("     leadingFrames not set  "); else printf("     leadingFrames=%-5ld set=%s", vals[i], ac_err(sp));
        printf(" readback=%u decode=%s framesOut=%zu (dropped %ld) lag=%ld\n", (unsigned)rb.leadingFrames, ac_err(ds), fr, (long)all - (long)fr, measure_lag((float *)pcm, fr));
        free(pcm); AudioConverterDispose(c); }

    printf(" (2) AudioConverterReset with PrimeInfo.leadingFrames=%u set once:\n", (unsigned)epi.leadingFrames);
    { AudioConverterRef c = make_dec(fmt, fpp, cookie, cl); AudioConverterPrimeInfo pi = {epi.leadingFrames, 0}; AudioConverterSetProperty(c, kAudioConverterPrimeInfo, sizeof pi, &pi);
      for (int pass = 1; pass <= 3; pass++) { void *pcm = NULL; size_t fr = 0; OSStatus ds = ac_decode_all(c, &out, enc.pk, enc.n, &pcm, &fr, NULL);
          AudioConverterPrimeInfo rb = {0}; sz = sizeof rb; AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &rb);
          printf("     pass %d: decode=%s framesOut=%zu (dropped %ld) lag=%ld ; PrimeInfo readback lead=%u", pass, ac_err(ds), fr, (long)all - (long)fr, measure_lag((float *)pcm, fr), (unsigned)rb.leadingFrames);
          free(pcm); OSStatus rs = AudioConverterReset(c); printf(" ; AudioConverterReset=%s\n", ac_err(rs)); }
      // decode again WITHOUT reset after an end-of-stream: does the converter accept more input?
      void *pcm = NULL; size_t fr = 0; ac_decode_all(c, &out, enc.pk, enc.n, &pcm, &fr, NULL); free(pcm);
      pcm = NULL; size_t fr2 = 0; OSStatus ds = ac_decode_all(c, &out, enc.pk, enc.n, &pcm, &fr2, NULL);
      printf("     after end-of-stream WITHOUT reset: second pass decode=%s framesOut=%zu (first pass %zu)\n", ac_err(ds), fr2, fr); free(pcm);
      AudioConverterDispose(c); }

    printf(" (3) one FillComplexBuffer call per packet (capacity 8192 frames, proc returns 'strv' when it has no more):\n");
    for (int withPrime = 0; withPrime <= 1; withPrime++) { AudioConverterRef c = make_dec(fmt, fpp, cookie, cl);
        if (withPrime) { AudioConverterPrimeInfo pi = {epi.leadingFrames, 0}; AudioConverterSetProperty(c, kAudioConverterPrimeInfo, sizeof pi, &pi); }
        float *buf = (float *)malloc(8192 * CH * sizeof(float)); size_t total = 0; printf("     %s: frames per call:", withPrime ? "PrimeInfo.lead=enc" : "PrimeInfo not set  ");
        size_t hist_other = 0; OSStatus last = 0; UInt32 first8[8] = {0};
        for (size_t i = 0; i < enc.n; i++) { OneShot s = {&enc.pk[i], 0, 0, {0}}; AudioBufferList abl; abl.mNumberBuffers = 1; abl.mBuffers[0].mNumberChannels = CH; abl.mBuffers[0].mData = buf; abl.mBuffers[0].mDataByteSize = 8192 * CH * 4;
            UInt32 io = 8192; last = AudioConverterFillComplexBuffer(c, oneshot_proc, &s, &io, &abl, NULL); total += io; if (i < 8) first8[i] = io; else if (io != fpp) hist_other++; }
        for (int i = 0; i < 8; i++) printf(" %u", (unsigned)first8[i]);
        printf(" ... (later calls != %u: %zu) status of calls='%s' total so far=%zu", (unsigned)fpp, hist_other, ac_err(last), total);
        OneShot s = {NULL, 1, 1, {0}}; AudioBufferList abl; abl.mNumberBuffers = 1; abl.mBuffers[0].mNumberChannels = CH; abl.mBuffers[0].mData = buf; abl.mBuffers[0].mDataByteSize = 8192 * CH * 4;
        UInt32 io = 8192; OSStatus fs = AudioConverterFillComplexBuffer(c, oneshot_proc, &s, &io, &abl, NULL);
        printf(" ; end-of-stream call: status=%s frames=%u ; grand total=%zu of %zu\n", ac_err(fs), (unsigned)io, total + io, all);
        free(buf); AudioConverterDispose(c); }
    free(enc.pk); free(enc.store); free(enc.offs);
}

int main(void) {
    g_frames = RATE * 4; g_pcm = (float *)malloc(g_frames * CH * sizeof(float)); float lp = 0;
    for (size_t i = 0; i < g_frames; i++) { lp = 0.7f * lp + 0.3f * noise(); g_pcm[i * 2] = g_pcm[i * 2 + 1] = 0.3f * lp + (float)(0.2 * sin(2 * M_PI * 440 * i / RATE)); }
    run(kAudioFormatMPEG4AAC, "AAC-LC", 128000);
    run(kAudioFormatOpus, "Opus", 96000);
    return 0;
}
