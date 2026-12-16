// p10_encoder_shapes.c - which encoder shapes AudioConverterNew accepts for Opus and AAC:
// Opus frame durations (mFramesPerPacket), Opus/AAC sample rates and channel counts, input PCM
// formats (f32 planar, s16), and the PrimeInfo each one reports. Creates converters only.
#include "acutil.h"
static void try_enc(UInt32 fmt, Float64 rate, UInt32 ch, UInt32 fpp, AudioStreamBasicDescription in, const char *note) {
    AudioStreamBasicDescription out = {0}; out.mFormatID = fmt; out.mSampleRate = rate; out.mChannelsPerFrame = ch; out.mFramesPerPacket = fpp;
    AudioConverterRef c = NULL; OSStatus st = AudioConverterNew(&in, &out, &c); char b[16];
    printf("  '%s' out %.0f Hz %uch fpp=%-4u in %.0f Hz %s: New=%s", ac_fcc(fmt, b), rate, (unsigned)ch, (unsigned)fpp, in.mSampleRate, note, ac_err(st));
    if (c) { AudioStreamBasicDescription cur; UInt32 sz = sizeof cur; AudioConverterGetProperty(c, kAudioConverterCurrentOutputStreamDescription, &sz, &cur);
        AudioConverterPrimeInfo pi = {0}; sz = sizeof pi; AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &pi);
        UInt32 mx = 0; sz = sizeof mx; AudioConverterGetProperty(c, kAudioConverterPropertyMaximumOutputPacketSize, &sz, &mx);
        printf(" -> actual fpp=%u rate=%.0f prime.leading=%u maxPacket=%u", (unsigned)cur.mFramesPerPacket, cur.mSampleRate, (unsigned)pi.leadingFrames, (unsigned)mx); AudioConverterDispose(c); }
    printf("\n");
}
int main(void) {
    AudioStreamBasicDescription f32i = ac_pcm(48000, 2, 1, 32, 0);
    printf("Opus frame sizes at 48 kHz stereo (2.5/5/10/20/40/60 ms):\n");
    UInt32 fpps[] = {0, 120, 240, 480, 960, 1920, 2880, 1024}; for (int i = 0; i < 8; i++) try_enc(kAudioFormatOpus, 48000, 2, fpps[i], f32i, "f32 interleaved");
    printf("Opus rates/channels (input PCM at the same rate unless noted):\n");
    Float64 rates[] = {8000, 12000, 16000, 24000, 44100, 48000}; for (int i = 0; i < 6; i++) try_enc(kAudioFormatOpus, rates[i], 2, 0, ac_pcm(rates[i], 2, 1, 32, 0), "f32 interleaved");
    try_enc(kAudioFormatOpus, 48000, 2, 0, ac_pcm(44100, 2, 1, 32, 0), "f32 interleaved (SRC before the encoder)");
    try_enc(kAudioFormatOpus, 48000, 1, 0, ac_pcm(48000, 1, 1, 32, 0), "f32 mono");
    try_enc(kAudioFormatOpus, 48000, 2, 0, ac_pcm(48000, 2, 1, 32, 1), "f32 PLANAR");
    try_enc(kAudioFormatOpus, 48000, 2, 0, ac_pcm(48000, 2, 0, 16, 0), "s16 interleaved");
    printf("AAC-LC:\n");
    try_enc(kAudioFormatMPEG4AAC, 48000, 2, 0, ac_pcm(48000, 2, 1, 32, 1), "f32 PLANAR");
    try_enc(kAudioFormatMPEG4AAC, 48000, 2, 0, ac_pcm(48000, 2, 0, 16, 0), "s16 interleaved");
    try_enc(kAudioFormatMPEG4AAC, 44100, 2, 0, ac_pcm(48000, 2, 1, 32, 0), "f32 interleaved (SRC before the encoder)");
    try_enc(kAudioFormatMPEG4AAC, 48000, 1, 0, ac_pcm(48000, 1, 1, 32, 0), "f32 mono");
    try_enc(kAudioFormatMPEG4AAC, 96000, 2, 0, ac_pcm(96000, 2, 1, 32, 0), "f32 interleaved");
    try_enc(kAudioFormatMPEG4AAC, 48000, 2, 960, f32i, "f32 interleaved, fpp 960 requested");
    return 0;
}
