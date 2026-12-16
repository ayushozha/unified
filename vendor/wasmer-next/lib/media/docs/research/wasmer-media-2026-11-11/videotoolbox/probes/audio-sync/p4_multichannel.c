// p4_multichannel.c - 5.1 AAC through AudioConverter: which channel layouts the encoder
// offers, what channel order the decoder emits, what an explicit output layout does, and
// what happens when 6 decoded channels go to a 2-channel output (default vs downmix).
// Also checks planar vs interleaved delivery. Memory only.
#include "acutil.h"
#include <math.h>

#define RATE 48000
static const double kTone[6] = {300, 400, 500, 60, 700, 800}; // input ch0..5
static const char *kToneName[6] = {"in0(300Hz)", "in1(400Hz)", "in2(500Hz)", "in3(60Hz)", "in4(700Hz)", "in5(800Hz)"};

static double goertzel(const float *x, size_t n, size_t stride, double f) {
    double w = 2 * M_PI * f / RATE, c = 2 * cos(w), s0 = 0, s1 = 0, s2 = 0;
    for (size_t i = 0; i < n; i++) { s0 = x[i * stride] + c * s1 - s2; s2 = s1; s1 = s0; }
    return sqrt(s1 * s1 + s2 * s2 - c * s1 * s2) * 2 / n;
}

static void print_layout(AudioConverterRef c, UInt32 prop, const char *name) {
    UInt32 sz = 0; Boolean w; OSStatus st = AudioConverterGetPropertyInfo(c, prop, &sz, &w);
    if (st || sz < 12) { printf("  %s: %s (size %u)\n", name, ac_err(st), (unsigned)sz); return; }
    AudioChannelLayout *l = (AudioChannelLayout *)calloc(1, sz); st = AudioConverterGetProperty(c, prop, &sz, l);
    printf("  %s: %s tag=(%u<<16)|%u bitmap=0x%x ndesc=%u", name, ac_err(st), (unsigned)(l->mChannelLayoutTag >> 16), (unsigned)(l->mChannelLayoutTag & 0xffff), (unsigned)l->mChannelBitmap, (unsigned)l->mNumberChannelDescriptions);
    for (UInt32 i = 0; i < l->mNumberChannelDescriptions && sz >= 12 + (i + 1) * sizeof(AudioChannelDescription); i++) printf(" [%u]", (unsigned)l->mChannelDescriptions[i].mChannelLabel);
    printf("\n"); free(l);
}

typedef struct { const AcPacket *pk; size_t n; } Stream;

// decode to outCh channels (interleaved or planar), then print the tone matrix
static void decode_matrix(const char *label, const Stream *s, const void *cookie, UInt32 cookieLen, UInt32 outCh, int planar,
                          UInt32 outLayoutTag, int downmix, UInt32 inLayoutTag) {
    AudioStreamBasicDescription in = {0}; in.mFormatID = kAudioFormatMPEG4AAC; in.mSampleRate = RATE; in.mChannelsPerFrame = 6; in.mFramesPerPacket = 1024;
    AudioStreamBasicDescription out = ac_pcm(RATE, outCh, 1, 32, planar);
    AudioConverterRef c = NULL; OSStatus st = AudioConverterNew(&in, &out, &c);
    printf("\n[%s] AudioConverterNew=%s\n", label, ac_err(st)); if (st) return;
    st = AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, cookieLen, cookie); printf("  set cookie: %s\n", ac_err(st));
    if (inLayoutTag) { AudioChannelLayout l = {0}; l.mChannelLayoutTag = inLayoutTag; st = AudioConverterSetProperty(c, kAudioConverterInputChannelLayout, sizeof l, &l); printf("  set kAudioConverterInputChannelLayout tag %u: %s\n", (unsigned)(inLayoutTag >> 16), ac_err(st)); }
    if (outLayoutTag) { AudioChannelLayout l = {0}; l.mChannelLayoutTag = outLayoutTag; st = AudioConverterSetProperty(c, kAudioConverterOutputChannelLayout, sizeof l, &l); printf("  set kAudioConverterOutputChannelLayout tag %u: %s\n", (unsigned)(outLayoutTag >> 16), ac_err(st)); }
    if (downmix) { UInt32 v = 1; st = AudioConverterSetProperty(c, kAudioConverterPropertyPerformDownmix, sizeof v, &v); printf("  set kAudioConverterPropertyPerformDownmix=1: %s\n", ac_err(st)); }
    print_layout(c, kAudioConverterInputChannelLayout, "decoder InputChannelLayout");
    print_layout(c, kAudioConverterOutputChannelLayout, "decoder OutputChannelLayout");
    // decode, keeping every channel
    AcPacketSource src = {0}; src.pk = s->pk; src.n = s->n; src.per_call = 1;
    UInt32 nb = planar ? outCh : 1, chunk = 4096, bpf = out.mBytesPerFrame; size_t cap = (s->n + 4) * 1024, got = 0;
    float **acc = (float **)calloc(nb, sizeof(float *)); uint8_t **tmp = (uint8_t **)calloc(nb, sizeof(uint8_t *));
    for (UInt32 b = 0; b < nb; b++) { acc[b] = (float *)calloc(cap, bpf); tmp[b] = (uint8_t *)malloc(chunk * bpf); }
    AudioBufferList *abl = (AudioBufferList *)calloc(1, sizeof(AudioBufferList) + sizeof(AudioBuffer) * nb);
    for (;;) { abl->mNumberBuffers = nb; for (UInt32 b = 0; b < nb; b++) { abl->mBuffers[b].mNumberChannels = planar ? 1 : outCh; abl->mBuffers[b].mData = tmp[b]; abl->mBuffers[b].mDataByteSize = chunk * bpf; }
        UInt32 io = chunk; st = AudioConverterFillComplexBuffer(c, ac_packet_proc, &src, &io, abl, NULL);
        if (io && got + io <= cap) { for (UInt32 b = 0; b < nb; b++) memcpy((uint8_t *)acc[b] + got * bpf, tmp[b], (size_t)io * bpf); got += io; }
        if (st || !io) break; }
    printf("  decode=%s frames=%zu buffers=%u (bytes/frame per buffer %u)\n", ac_err(st), got, (unsigned)nb, (unsigned)bpf);
    printf("  amplitude of each input tone found in each OUTPUT channel (input amplitude was 0.25):\n");
    printf("  %-8s", ""); for (int t = 0; t < 6; t++) printf(" %11s", kToneName[t]); printf("\n");
    size_t n = 48000, off = 8192; if (got < off + n) { printf("  too few frames\n"); goto done; }
    for (UInt32 ch = 0; ch < outCh; ch++) { printf("  out%-5u", (unsigned)ch);
        for (int t = 0; t < 6; t++) { const float *x = planar ? acc[ch] + off : acc[0] + off * outCh + ch; double a = goertzel(x, n, planar ? 1 : outCh, kTone[t]); printf(" %11.3f", a); }
        printf("\n"); }
done:
    for (UInt32 b = 0; b < nb; b++) { free(acc[b]); free(tmp[b]); } free(acc); free(tmp); free(abl); free(src.scratch); AudioConverterDispose(c);
}

int main(void) {
    size_t frames = RATE * 3; float *pcm = (float *)malloc(frames * 6 * sizeof(float));
    for (size_t i = 0; i < frames; i++) for (int ch = 0; ch < 6; ch++) pcm[i * 6 + ch] = (float)(0.25 * sin(2 * M_PI * kTone[ch] * i / RATE));
    AudioStreamBasicDescription in = ac_pcm(RATE, 6, 1, 32, 0), out = {0}; out.mFormatID = kAudioFormatMPEG4AAC; out.mSampleRate = RATE; out.mChannelsPerFrame = 6;
    AudioConverterRef e = NULL; OSStatus st = AudioConverterNew(&in, &out, &e); printf("encoder AudioConverterNew(6ch AAC)=%s\n", ac_err(st)); if (st) return 1;
    UInt32 sz = 0; Boolean w; st = AudioConverterGetPropertyInfo(e, kAudioConverterAvailableEncodeChannelLayoutTags, &sz, &w);
    UInt32 tags[64]; if (sz > sizeof tags) sz = sizeof tags; st = AudioConverterGetProperty(e, kAudioConverterAvailableEncodeChannelLayoutTags, &sz, tags);
    printf("AvailableEncodeChannelLayoutTags (%s):", ac_err(st)); for (UInt32 i = 0; i < sz / 4; i++) printf(" (%u<<16)|%u", (unsigned)(tags[i] >> 16), (unsigned)(tags[i] & 0xffff)); printf("\n");
    printf("before setting anything:\n"); print_layout(e, kAudioConverterInputChannelLayout, "encoder InputChannelLayout"); print_layout(e, kAudioConverterOutputChannelLayout, "encoder OutputChannelLayout");
    AudioChannelLayout il = {0}; il.mChannelLayoutTag = kAudioChannelLayoutTag_MPEG_5_1_A; // L R C LFE Ls Rs (SMPTE / WAVE / Web Audio order)
    st = AudioConverterSetProperty(e, kAudioConverterInputChannelLayout, sizeof il, &il); printf("set encoder InputChannelLayout = MPEG_5_1_A (L R C LFE Ls Rs): %s\n", ac_err(st));
    print_layout(e, kAudioConverterInputChannelLayout, "encoder InputChannelLayout"); print_layout(e, kAudioConverterOutputChannelLayout, "encoder OutputChannelLayout");
    UInt32 br = 320000; st = AudioConverterSetProperty(e, kAudioConverterEncodeBitRate, sizeof br, &br); printf("set bitrate 320000: %s\n", ac_err(st));
    AcEncoded enc; st = ac_encode_all(e, &in, pcm, frames, 1024, &enc);
    uint8_t cookie[256]; UInt32 cl = sizeof cookie; AudioConverterGetProperty(e, kAudioConverterCompressionMagicCookie, &cl, cookie);
    printf("encode=%s packets=%zu\n", ac_err(st), enc.n); ac_hex("cookie", cookie, cl);
    // ASC is the 2+ bytes after tag 05 80 80 80 len
    for (UInt32 i = 0; i + 6 < cl; i++) if (cookie[i] == 0x05 && cookie[i + 1] == 0x80) { const uint8_t *a = cookie + i + 5; printf("ASC: %02x %02x -> objectType=%u freqIndex=%u channelConfiguration=%u\n", a[0], a[1], a[0] >> 3, ((a[0] & 7) << 1) | (a[1] >> 7), (a[1] >> 3) & 15); break; }
    AudioConverterDispose(e);
    Stream s = {enc.pk, enc.n};
    printf("\nInput tones: in0=L 300Hz, in1=R 400Hz, in2=C 500Hz, in3=LFE 60Hz, in4=Ls 700Hz, in5=Rs 800Hz (MPEG_5_1_A order)\n");
    decode_matrix("A: 6ch interleaved, nothing set", &s, cookie, cl, 6, 0, 0, 0, 0);
    decode_matrix("B: 6ch interleaved, output layout MPEG_5_1_A", &s, cookie, cl, 6, 0, kAudioChannelLayoutTag_MPEG_5_1_A, 0, 0);
    decode_matrix("C: 6ch planar, output layout MPEG_5_1_A", &s, cookie, cl, 6, 1, kAudioChannelLayoutTag_MPEG_5_1_A, 0, 0);
    decode_matrix("D: 2ch interleaved, nothing set", &s, cookie, cl, 2, 0, 0, 0, 0);
    decode_matrix("E: 2ch interleaved, output layout Stereo", &s, cookie, cl, 2, 0, kAudioChannelLayoutTag_Stereo, 0, 0);
    decode_matrix("F: 2ch interleaved, PerformDownmix=1", &s, cookie, cl, 2, 0, 0, 1, 0);
    decode_matrix("G: 2ch, output layout Stereo + PerformDownmix=1", &s, cookie, cl, 2, 0, kAudioChannelLayoutTag_Stereo, 1, 0);
    return 0;
}
