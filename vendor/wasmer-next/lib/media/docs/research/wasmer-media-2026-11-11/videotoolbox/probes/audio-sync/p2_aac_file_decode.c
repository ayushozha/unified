// p2_aac_file_decode.c - decode the AAC-LC track of a fragmented MP4 with AudioConverter,
// trying every plausible magic-cookie layout, several output PCM formats and in-converter
// sample-rate conversion. Decodes to memory only.
// usage: p2_aac_file_decode <file.mp4>
#include "acutil.h"
#include "fmp4.h"
#include <math.h>

static AcPacket *g_pk; static size_t g_n;

static void run(const char *label, const AudioStreamBasicDescription *in, const void *cookie, size_t cookieLen,
                const AudioStreamBasicDescription *out, int verbose) {
    AudioConverterRef c = NULL;
    OSStatus st = AudioConverterNew(in, out, &c);
    if (st) { printf("  %-34s AudioConverterNew=%s\n", label, ac_err(st)); return; }
    OSStatus cs = noErr;
    if (cookie) cs = AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, (UInt32)cookieLen, cookie);
    AudioConverterPrimeInfo pi = {0}; UInt32 sz = sizeof pi;
    OSStatus ps = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &pi);
    UInt32 pm = 99; sz = sizeof pm; AudioConverterGetProperty(c, kAudioConverterPrimeMethod, &sz, &pm);
    AudioStreamBasicDescription cur; sz = sizeof cur; AudioConverterGetProperty(c, kAudioConverterCurrentInputStreamDescription, &sz, &cur);
    void *pcm = NULL; size_t frames = 0, calls = 0;
    OSStatus ds = ac_decode_all(c, out, g_pk, g_n, &pcm, &frames, &calls);
    // first frame whose |sample| exceeds 1e-4 (channel 0)
    long first = -1; double peak = 0;
    for (size_t i = 0; i < frames; i++) {
        double v;
        if (out->mFormatFlags & kAudioFormatFlagIsFloat) v = ((float *)pcm)[i * ((out->mFormatFlags & kAudioFormatFlagIsNonInterleaved) ? 1 : out->mChannelsPerFrame)];
        else v = ((int16_t *)pcm)[i * out->mChannelsPerFrame] / 32768.0;
        if (fabs(v) > peak) peak = fabs(v);
        if (first < 0 && fabs(v) > 1e-4) first = (long)i;
    }
    printf("  %-34s setCookie=%s decode=%s frames=%zu (packets*1024=%zu, diff=%ld) firstNonSilent=%ld peak=%.3f prime{lead=%u trail=%u get=%s method=%u} curIn{rate=%.0f ch=%u fpp=%u}\n",
           label, cookie ? ac_err(cs) : "n/a", ac_err(ds), frames, g_n * 1024, (long)frames - (long)(g_n * 1024), first, peak,
           (unsigned)pi.leadingFrames, (unsigned)pi.trailingFrames, ac_err(ps), (unsigned)pm, cur.mSampleRate, (unsigned)cur.mChannelsPerFrame, (unsigned)cur.mFramesPerPacket);
    if (verbose && out->mChannelsPerFrame == 2 && (out->mFormatFlags & kAudioFormatFlagIsFloat) && !(out->mFormatFlags & kAudioFormatFlagIsNonInterleaved)) {
        double p1 = 0, diff = 0; for (size_t i = 0; i < frames; i++) { double l = ((float *)pcm)[i * 2], r = ((float *)pcm)[i * 2 + 1]; if (fabs(r) > p1) p1 = fabs(r); if (fabs(l - r) > diff) diff = fabs(l - r); }
        printf("      mono source -> 2ch output: peak(ch0)=%.3f peak(ch1)=%.3f max|ch0-ch1|=%.6f\n", peak, p1, diff);
    }
    free(pcm); AudioConverterDispose(c);
}

static void format_info(const char *label, const void *cookie, size_t len) {
    AudioStreamBasicDescription a = {0}; a.mFormatID = kAudioFormatMPEG4AAC; UInt32 sz = sizeof a;
    OSStatus st = AudioFormatGetProperty(kAudioFormatProperty_FormatInfo, (UInt32)len, cookie, &sz, &a);
    printf("  FormatInfo(%-28s) = %s -> rate=%.0f ch=%u fpp=%u flags=0x%x\n", label, ac_err(st), a.mSampleRate, (unsigned)a.mChannelsPerFrame, (unsigned)a.mFramesPerPacket, (unsigned)a.mFormatFlags);
}

int main(int argc, char **argv) {
    if (argc < 2) { fprintf(stderr, "usage: %s file.mp4\n", argv[0]); return 2; }
    Fmp4 f; if (fmp4_open(&f, argv[1]) || !f.esds) { fprintf(stderr, "no esds\n"); return 1; }
    size_t ascLen = 0; const uint8_t *asc = esds_find_asc(f.esds, f.esds_len, &ascLen);
    printf("file: timescale=%u entry{rate=%u ch=%u} samples=%zu trexDur=%u elst=%d\n", f.timescale, f.sample_rate, f.channels, f.nsamples, f.trex_duration, f.has_elst);
    ac_hex("esds box payload (with version/flags)", f.esds_full, f.esds_full_len);
    ac_hex("AudioSpecificConfig", asc, ascLen);
    unsigned objType = asc[0] >> 3, freqIdx = ((asc[0] & 7) << 1) | (asc[1] >> 7), chanCfg = (asc[1] >> 3) & 15;
    printf("ASC: audioObjectType=%u samplingFrequencyIndex=%u channelConfiguration=%u\n", objType, freqIdx, chanCfg);
    g_n = f.nsamples; g_pk = (AcPacket *)calloc(g_n, sizeof(AcPacket));
    uint64_t durTotal = 0; UInt32 minS = ~0u, maxS = 0;
    for (size_t i = 0; i < g_n; i++) { g_pk[i].data = f.data + f.samples[i].offset; g_pk[i].size = f.samples[i].size; g_pk[i].frames = f.samples[i].duration;
        durTotal += f.samples[i].duration; if (g_pk[i].size < minS) minS = g_pk[i].size; if (g_pk[i].size > maxS) maxS = g_pk[i].size; }
    printf("packets=%zu total duration=%llu ticks (%.4f s) packet bytes min=%u max=%u; first sample dts=%llu\n", g_n, (unsigned long long)durTotal, (double)durTotal / f.timescale, minS, maxS, (unsigned long long)f.samples[0].dts);

    // The DecoderConfigDescriptor (tag 4 ...) alone: skip tag3 header (tag,len,ES_ID(2),flags(1))
    const uint8_t *dcd = f.esds + 5; size_t dcdLen = f.esds_len - 5;

    printf("\n[A] kAudioFormatProperty_FormatInfo from each cookie layout\n");
    format_info("raw AudioSpecificConfig", asc, ascLen);
    format_info("ES_Descriptor (esds w/o ver/flags)", f.esds, f.esds_len);
    format_info("esds payload with ver/flags", f.esds_full, f.esds_full_len);
    format_info("DecoderConfigDescriptor", dcd, dcdLen);

    // NOTE: the mp4a sample entry says channelcount=2 while the ASC says channelConfiguration=1.
    // The ASC is authoritative; "ch" below is the ASC value, and section [C] feeds the sample-entry value.
    UInt32 ch = chanCfg;
    printf("using channels=%u from the ASC (sample entry says %u)\n", (unsigned)ch, f.channels);
    AudioStreamBasicDescription in = {0}; in.mFormatID = kAudioFormatMPEG4AAC; in.mSampleRate = f.timescale; in.mChannelsPerFrame = ch; in.mFramesPerPacket = 1024;
    AudioStreamBasicDescription f32 = ac_pcm(f.timescale, ch, 1, 32, 0);

    printf("\n[B] cookie layouts, input ASBD fully specified (rate/channels/fpp), output f32 interleaved same rate\n");
    run("no cookie", &in, NULL, 0, &f32, 0);
    run("raw AudioSpecificConfig", &in, asc, ascLen, &f32, 0);
    run("ES_Descriptor (esds w/o ver/flags)", &in, f.esds, f.esds_len, &f32, 0);
    run("esds payload with ver/flags", &in, f.esds_full, f.esds_full_len, &f32, 0);
    run("DecoderConfigDescriptor", &in, dcd, dcdLen, &f32, 0);
    uint8_t junk[5] = {0xde, 0xad, 0xbe, 0xef, 0x00};
    run("garbage cookie", &in, junk, sizeof junk, &f32, 0);
    uint8_t wrongAsc[2] = {0x11, 0x90}; // AAC-LC, 48000 Hz, stereo: contradicts the ASBD and the stream
    run("ASC that contradicts stream", &in, wrongAsc, 2, &f32, 0);

    printf("\n[C] wrong / incomplete input ASBD\n");
    AudioStreamBasicDescription in0 = in; in0.mFramesPerPacket = 0;
    run("fpp=0, raw ASC", &in0, asc, ascLen, &f32, 0);
    AudioStreamBasicDescription inW = in; inW.mSampleRate = 48000;
    AudioStreamBasicDescription f32w = ac_pcm(48000, ch, 1, 32, 0);
    run("ASBD says 48000, raw ASC (44100)", &inW, asc, ascLen, &f32w, 0);
    AudioStreamBasicDescription inS = in; inS.mChannelsPerFrame = 2;
    AudioStreamBasicDescription f32s = ac_pcm(f.timescale, 2, 1, 32, 0);
    run("ASBD says 2ch, raw ASC (mono)", &inS, asc, ascLen, &f32s, 0);
    run("ASBD says 2ch, ES_Descriptor", &inS, f.esds, f.esds_len, &f32s, 0);
    run("ASBD says 2ch, no cookie", &inS, NULL, 0, &f32s, 0);
    AudioStreamBasicDescription inZ = {0}; inZ.mFormatID = kAudioFormatMPEG4AAC; // everything else zero
    { AudioConverterRef c = NULL; OSStatus st = AudioConverterNew(&inZ, &f32, &c); printf("  ASBD with only mFormatID set: AudioConverterNew=%s\n", ac_err(st)); if (c) AudioConverterDispose(c); }
    AudioStreamBasicDescription inF = {0}; inF.mFormatID = kAudioFormatMPEG4AAC; UInt32 fsz = sizeof inF;
    AudioFormatGetProperty(kAudioFormatProperty_FormatInfo, (UInt32)f.esds_len, f.esds, &fsz, &inF);
    run("ASBD from FormatInfo(ES_Descriptor)", &inF, f.esds, f.esds_len, &f32, 0);

    printf("\n[D] output formats and in-converter conversion (raw ASC cookie)\n");
    AudioStreamBasicDescription o;
    o = ac_pcm(f.timescale, ch, 1, 32, 1); run("f32 planar", &in, asc, ascLen, &o, 0);
    o = ac_pcm(f.timescale, ch, 0, 16, 0); run("s16 interleaved", &in, asc, ascLen, &o, 0);
    o = ac_pcm(f.timescale, ch, 0, 32, 0); run("s32 interleaved", &in, asc, ascLen, &o, 0);
    o = ac_pcm(48000, ch, 1, 32, 0); run("f32 @48000 (SRC in converter)", &in, asc, ascLen, &o, 0);
    o = ac_pcm(48000, 2, 1, 32, 0); run("f32 @48000 stereo (SRC + upmix)", &in, asc, ascLen, &o, 1);
    o = ac_pcm(f.timescale, 2, 1, 32, 0); run("f32 stereo same rate (upmix only)", &in, asc, ascLen, &o, 1);
    o = ac_pcm(48000, 2, 1, 32, 1); run("f32 planar @48000 stereo", &in, asc, ascLen, &o, 0);
    o = ac_pcm(22050, ch, 0, 16, 0); run("s16 @22050", &in, asc, ascLen, &o, 0);
    return 0;
}
