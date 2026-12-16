// p3_roundtrip.c - encode PCM with AudioConverter (AAC-LC, HE-AAC, Opus, FLAC, ALAC),
// inspect the encoder (bitrate keys, cookie, prime info, packets), then decode the
// packets back with several magic-cookie layouts and measure the real codec delay by
// cross-correlating the decoded PCM with the original. Also times encode and decode.
// Everything stays in memory; nothing is played.
// usage: p3_roundtrip [seconds=20]
#include "acutil.h"
#include <math.h>

#define RATE 48000
#define CH 2
static float *g_pcm; static size_t g_frames;

static uint32_t xs = 0x12345678;
static float noise(void) { xs ^= xs << 13; xs ^= xs >> 17; xs ^= xs << 5; return (float)((int32_t)xs) / 2147483648.0f; }

static void make_signal(double seconds) {
    g_frames = (size_t)(seconds * RATE);
    g_pcm = (float *)malloc(g_frames * CH * sizeof(float));
    float lp = 0;
    for (size_t i = 0; i < g_frames; i++) {
        lp = 0.7f * lp + 0.3f * noise();                       // mildly low-passed noise: sharp correlation peak
        double t = (double)i / RATE;
        g_pcm[i * 2] = (float)(0.2 * sin(2 * M_PI * 440 * t)) + 0.25f * lp;
        g_pcm[i * 2 + 1] = (float)(0.2 * sin(2 * M_PI * 660 * t)) + 0.25f * lp;
    }
}

// lag (in frames) at which decoded channel 0 best matches original channel 0
static long measure_lag(const float *dec, size_t decFrames, UInt32 decStride, double *corrOut) {
    const size_t W0 = 24000, WN = 16384; long best = 0; double bestC = -1e30, eo = 0;
    for (size_t i = 0; i < WN; i++) eo += (double)g_pcm[(W0 + i) * 2] * g_pcm[(W0 + i) * 2];
    for (long lag = -2048; lag < 8192; lag++) {
        if ((long)W0 + lag < 0 || W0 + WN + (size_t)(lag > 0 ? lag : 0) >= decFrames) continue;
        double c = 0, ed = 0;
        for (size_t i = 0; i < WN; i++) { double d = dec[(W0 + i + lag) * decStride]; c += (double)g_pcm[(W0 + i) * 2] * d; ed += d * d; }
        c /= sqrt(eo * ed) + 1e-30;
        if (c > bestC) { bestC = c; best = lag; }
    }
    if (corrOut) *corrOut = bestC; return best;
}

static void try_u32(AudioConverterRef c, UInt32 prop, const char *name, UInt32 val) {
    OSStatus st = AudioConverterSetProperty(c, prop, sizeof val, &val);
    UInt32 back = 0, sz = sizeof back; OSStatus g = AudioConverterGetProperty(c, prop, &sz, &back);
    printf("    set %-44s = %-7u -> %s ; readback %s %u\n", name, (unsigned)val, ac_err(st), ac_err(g), (unsigned)back);
}
static void get_u32(AudioConverterRef c, UInt32 prop, const char *name) {
    UInt32 v = 0, sz = sizeof v; OSStatus g = AudioConverterGetProperty(c, prop, &sz, &v);
    printf("    get %-44s -> %s %u\n", name, ac_err(g), (unsigned)v);
}
static void list_ranges(AudioConverterRef c, UInt32 prop, const char *name) {
    UInt32 sz = 0; Boolean w; OSStatus st = AudioConverterGetPropertyInfo(c, prop, &sz, &w);
    if (st || !sz) { printf("    %s: %s\n", name, ac_err(st)); return; }
    AudioValueRange *r = (AudioValueRange *)malloc(sz); st = AudioConverterGetProperty(c, prop, &sz, r);
    printf("    %s (%s):", name, ac_err(st));
    for (UInt32 i = 0; i < sz / sizeof *r; i++) { if (r[i].mMinimum == r[i].mMaximum) printf(" %.0f", r[i].mMinimum); else printf(" %.0f-%.0f", r[i].mMinimum, r[i].mMaximum); }
    printf("\n"); free(r);
}
static void show_prime(AudioConverterRef c, const char *label) {
    AudioConverterPrimeInfo pi = {0}; UInt32 sz = sizeof pi; OSStatus st = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &pi);
    printf("    %-28s kAudioConverterPrimeInfo -> %s leading=%u trailing=%u\n", label, ac_err(st), (unsigned)pi.leadingFrames, (unsigned)pi.trailingFrames);
}

typedef struct { const char *label; const uint8_t *cookie; size_t len; int setPrime; UInt32 primeLead; UInt32 inFormat; Float64 inRate; UInt32 inFpp; } DecCase;

static void decode_case(UInt32 fmt, UInt32 fpp, const AcEncoded *enc, const DecCase *dc, double *xrt) {
    AudioStreamBasicDescription in = {0}; in.mFormatID = dc->inFormat ? dc->inFormat : fmt; in.mSampleRate = dc->inRate ? dc->inRate : RATE;
    in.mChannelsPerFrame = CH; in.mFramesPerPacket = dc->inFpp ? dc->inFpp : fpp;
    AudioStreamBasicDescription out = ac_pcm(RATE, CH, 1, 32, 0);
    AudioConverterRef c = NULL; OSStatus st = AudioConverterNew(&in, &out, &c);
    if (st) { printf("    decode[%-34s] AudioConverterNew=%s\n", dc->label, ac_err(st)); return; }
    OSStatus cs = noErr; if (dc->cookie) cs = AudioConverterSetProperty(c, kAudioConverterDecompressionMagicCookie, (UInt32)dc->len, dc->cookie);
    AudioConverterPrimeInfo pi0 = {0}; UInt32 sz = sizeof pi0; OSStatus g0 = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &pi0);
    OSStatus sp = 1;
    if (dc->setPrime) { AudioConverterPrimeInfo pi = {dc->primeLead, 0}; sp = AudioConverterSetProperty(c, kAudioConverterPrimeInfo, sizeof pi, &pi); }
    void *pcm = NULL; size_t frames = 0, calls = 0;
    double t0 = ac_now_s(); OSStatus ds = ac_decode_all(c, &out, enc->pk, enc->n, &pcm, &frames, &calls); double t1 = ac_now_s();
    double corr = 0; long lag = frames > 60000 ? measure_lag((float *)pcm, frames, CH, &corr) : -99999;
    size_t pkFrames = 0; for (size_t i = 0; i < enc->n; i++) pkFrames += enc->pk[i].frames;
    printf("    decode[%-34s] setCookie=%-4s primeDefault{%s %u,%u}%s decode=%-4s framesOut=%zu (sum of packet frames %zu, input %zu) lag=%ld corr=%.3f  %.0fx realtime\n",
           dc->label, dc->cookie ? ac_err(cs) : "n/a", ac_err(g0), (unsigned)pi0.leadingFrames, (unsigned)pi0.trailingFrames,
           dc->setPrime ? (sp ? " setPrime=FAILED" : " setPrime=ok") : "", ac_err(ds), frames, pkFrames, g_frames, lag, corr,
           ((double)frames / RATE) / (t1 - t0));
    if (xrt) *xrt = ((double)frames / RATE) / (t1 - t0);
    free(pcm); AudioConverterDispose(c);
}

static size_t wrap_asc_in_esds(const uint8_t *asc, size_t ascLen, uint8_t *out, uint32_t avgBitrate) {
    // ES_Descriptor(tag 3){ ES_ID=0, flags=0, DecoderConfigDescriptor(tag 4){ objectType 0x40, streamType 0x15,
    //   bufferSizeDB(3)=0, maxBitrate, avgBitrate, DecoderSpecificInfo(tag 5){ASC} }, SLConfigDescriptor(tag 6){2} }
    size_t n = 0; size_t dcdLen = 13 + 2 + ascLen; size_t esLen = 3 + 2 + dcdLen + 3;
    out[n++] = 0x03; out[n++] = (uint8_t)esLen; out[n++] = 0; out[n++] = 0; out[n++] = 0;
    out[n++] = 0x04; out[n++] = (uint8_t)dcdLen; out[n++] = 0x40; out[n++] = 0x15; out[n++] = 0; out[n++] = 0; out[n++] = 0;
    for (int i = 0; i < 2; i++) { out[n++] = (uint8_t)(avgBitrate >> 24); out[n++] = (uint8_t)(avgBitrate >> 16); out[n++] = (uint8_t)(avgBitrate >> 8); out[n++] = (uint8_t)avgBitrate; }
    out[n++] = 0x05; out[n++] = (uint8_t)ascLen; memcpy(out + n, asc, ascLen); n += ascLen;
    out[n++] = 0x06; out[n++] = 0x01; out[n++] = 0x02;
    return n;
}
// find DecoderSpecificInfo inside an ES_Descriptor / DecoderConfigDescriptor (handles 0x80-extended lengths)
static const uint8_t *find_asc(const uint8_t *p, size_t n, size_t *len) {
    size_t i = 0;
    while (i < n) { uint8_t tag = p[i++]; size_t l = 0; int k = 0;
        while (i < n && k++ < 4) { uint8_t b = p[i++]; l = (l << 7) | (b & 0x7f); if (!(b & 0x80)) break; }
        if (tag == 3) { i += 3; continue; } if (tag == 4) { i += 13; continue; }
        if (tag == 5) { *len = l; return p + i; } i += l; }
    return NULL;
}

static void run_codec(UInt32 fmt, const char *name, UInt32 bitrate, UInt32 decFmtOverride) {
    char fb[16]; printf("\n=== %s ('%s') encode %d Hz %dch, %.1f s input ===\n", name, ac_fcc(fmt, fb), RATE, CH, (double)g_frames / RATE);
    AudioStreamBasicDescription in = ac_pcm(RATE, CH, 1, 32, 0), out = {0};
    out.mFormatID = fmt; out.mSampleRate = RATE; out.mChannelsPerFrame = CH;
    AudioConverterRef e = NULL; OSStatus st = AudioConverterNew(&in, &out, &e);
    if (st) { printf("  AudioConverterNew(encode)=%s\n", ac_err(st)); return; }
    printf("  encoder properties before any set:\n");
    get_u32(e, kAudioConverterEncodeBitRate, "kAudioConverterEncodeBitRate");
    get_u32(e, kAudioCodecPropertyBitRateControlMode, "kAudioCodecPropertyBitRateControlMode");
    get_u32(e, kAudioConverterCodecQuality, "kAudioConverterCodecQuality");
    get_u32(e, kAudioCodecPropertySoundQualityForVBR, "kAudioCodecPropertySoundQualityForVBR");
    get_u32(e, kAudioCodecPropertyDelayMode, "kAudioCodecPropertyDelayMode");
    get_u32(e, kAudioConverterPropertyMaximumOutputPacketSize, "kAudioConverterPropertyMaximumOutputPacketSize");
    list_ranges(e, kAudioConverterApplicableEncodeBitRates, "ApplicableEncodeBitRates");
    list_ranges(e, kAudioConverterApplicableEncodeSampleRates, "ApplicableEncodeSampleRates");
    show_prime(e, "default");
    if (bitrate) {
        printf("  rate-control keys:\n");
        for (UInt32 mode = 0; mode <= 3; mode++) { char nm[64]; snprintf(nm, sizeof nm, "kAudioCodecPropertyBitRateControlMode(%u)", (unsigned)mode); try_u32(e, kAudioCodecPropertyBitRateControlMode, nm, mode); }
        try_u32(e, kAudioCodecPropertySoundQualityForVBR, "kAudioCodecPropertySoundQualityForVBR", 90);
        try_u32(e, kAudioCodecPropertyBitRateControlMode, "kAudioCodecPropertyBitRateControlMode(CBR=0)", kAudioCodecBitRateControlMode_Constant);
        try_u32(e, kAudioConverterEncodeBitRate, "kAudioConverterEncodeBitRate", bitrate);
        try_u32(e, kAudioConverterEncodeBitRate, "kAudioConverterEncodeBitRate (odd value)", 100001);
        try_u32(e, kAudioConverterEncodeBitRate, "kAudioConverterEncodeBitRate", bitrate);
        try_u32(e, kAudioConverterCodecQuality, "kAudioConverterCodecQuality", kAudioConverterQuality_High);
        printf("  delay modes (kAudioCodecPropertyDelayMode):\n");
        for (UInt32 m = 0; m <= 2; m++) { UInt32 v = m; OSStatus s2 = AudioConverterSetProperty(e, kAudioCodecPropertyDelayMode, sizeof v, &v);
            char lb[32]; snprintf(lb, sizeof lb, "delayMode=%u set=%s", (unsigned)m, ac_err(s2)); show_prime(e, lb); }
        UInt32 v0 = 0; AudioConverterSetProperty(e, kAudioCodecPropertyDelayMode, sizeof v0, &v0);
    }
    AudioStreamBasicDescription cur; UInt32 sz = sizeof cur; AudioConverterGetProperty(e, kAudioConverterCurrentOutputStreamDescription, &sz, &cur);
    printf("  output ASBD: rate=%.0f ch=%u fpp=%u bytesPerPacket=%u flags=0x%x\n", cur.mSampleRate, (unsigned)cur.mChannelsPerFrame, (unsigned)cur.mFramesPerPacket, (unsigned)cur.mBytesPerPacket, (unsigned)cur.mFormatFlags);
    uint8_t cookieBefore[1024]; UInt32 cbLen = sizeof cookieBefore;
    OSStatus cb = AudioConverterGetProperty(e, kAudioConverterCompressionMagicCookie, &cbLen, cookieBefore);
    if (cb) { printf("  cookie before encoding: %s\n", ac_err(cb)); cbLen = 0; } else ac_hex("  cookie before encoding", cookieBefore, cbLen);
    AudioConverterPrimeInfo epi = {0}; sz = sizeof epi; AudioConverterGetProperty(e, kAudioConverterPrimeInfo, &sz, &epi);

    AcEncoded enc; double t0 = ac_now_s(); st = ac_encode_all(e, &in, g_pcm, g_frames, cur.mFramesPerPacket, &enc); double t1 = ac_now_s();
    uint8_t cookie[1024]; UInt32 cLen = sizeof cookie; OSStatus ca = AudioConverterGetProperty(e, kAudioConverterCompressionMagicCookie, &cLen, cookie);
    if (ca) { printf("  cookie after encoding: %s\n", ac_err(ca)); cLen = 0; } else ac_hex("  cookie after encoding ", cookie, cLen);
    show_prime(e, "after encoding");
    UInt32 mn = ~0u, mx = 0; size_t total = 0, pkFrames = 0; UInt32 fmin = ~0u, fmax = 0;
    for (size_t i = 0; i < enc.n; i++) { UInt32 s = enc.pk[i].size; if (s < mn) mn = s; if (s > mx) mx = s; total += s; pkFrames += enc.pk[i].frames;
        if (enc.pk[i].frames < fmin) fmin = enc.pk[i].frames; if (enc.pk[i].frames > fmax) fmax = enc.pk[i].frames; }
    printf("  encode status=%s packets=%zu bytes: min=%u avg=%.1f max=%u; frames/packet min=%u max=%u (%.2f ms); sum packet frames=%zu vs input %zu (extra %ld); measured bitrate=%.0f bit/s; encode %.0fx realtime\n",
           ac_err(st), enc.n, mn, (double)total / enc.n, mx, fmin, fmax, 1000.0 * fmax / RATE, pkFrames, g_frames, (long)pkFrames - (long)g_frames,
           total * 8.0 / ((double)g_frames / RATE), ((double)g_frames / RATE) / (t1 - t0));
    printf("  first packet bytes:"); for (UInt32 i = 0; i < 8 && i < enc.pk[0].size; i++) printf(" %02x", enc.pk[0].data[i]); printf("\n");
    AudioConverterDispose(e);

    UInt32 fpp = cur.mFramesPerPacket; UInt32 dfmt = decFmtOverride ? decFmtOverride : fmt;
    DecCase dc = {0};
    dc = (DecCase){"cookie as returned", cookie, cLen, 0, 0, dfmt, 0, 0}; double xrt = 0; decode_case(fmt, fpp, &enc, &dc, &xrt);
    dc = (DecCase){"no cookie", NULL, 0, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
    dc = (DecCase){"returned cookie + PrimeInfo.lead=enc", cookie, cLen, 1, epi.leadingFrames, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);

    if (fmt == kAudioFormatMPEG4AAC || fmt == kAudioFormatMPEG4AAC_HE) {
        size_t ascLen = 0; const uint8_t *asc = find_asc(cookie, cLen, &ascLen);
        if (asc) { ac_hex("  AudioSpecificConfig found inside the cookie", asc, ascLen);
            dc = (DecCase){"raw AudioSpecificConfig", asc, ascLen, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            uint8_t wrapped[128]; size_t wl = wrap_asc_in_esds(asc, ascLen, wrapped, bitrate);
            ac_hex("  ES_Descriptor rebuilt by the probe from the ASC", wrapped, wl);
            dc = (DecCase){"ES_Descriptor rebuilt from ASC", wrapped, wl, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            uint8_t full[132] = {0, 0, 0, 0}; memcpy(full + 4, wrapped, wl);
            dc = (DecCase){"esds box payload (ver/flags + ESD)", full, wl + 4, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            if (fmt == kAudioFormatMPEG4AAC_HE) {
                dc = (DecCase){"'aac ' ASBD 48000/2048 + cookie", cookie, cLen, 0, 0, kAudioFormatMPEG4AAC, 48000, 2048}; decode_case(fmt, fpp, &enc, &dc, NULL);
                dc = (DecCase){"'aac ' ASBD 24000/1024 + cookie", cookie, cLen, 0, 0, kAudioFormatMPEG4AAC, 24000, 1024}; decode_case(fmt, fpp, &enc, &dc, NULL);
                dc = (DecCase){"'aac ' ASBD 24000/1024 no cookie", NULL, 0, 0, 0, kAudioFormatMPEG4AAC, 24000, 1024}; decode_case(fmt, fpp, &enc, &dc, NULL);
            }
        }
    }
    if (fmt == kAudioFormatOpus) {
        uint8_t head[19] = {'O', 'p', 'u', 's', 'H', 'e', 'a', 'd', 1, CH, (uint8_t)(epi.leadingFrames & 0xff), (uint8_t)(epi.leadingFrames >> 8), 0x80, 0xbb, 0, 0, 0, 0, 0};
        dc = (DecCase){"OpusHead (19 bytes, RFC 7845)", head, 19, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
        dc = (DecCase){"OpusHead + PrimeInfo.lead=preSkip", head, 19, 1, epi.leadingFrames, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
        uint8_t dops[11] = {0, CH, (uint8_t)(epi.leadingFrames >> 8), (uint8_t)(epi.leadingFrames & 0xff), 0, 0, 0xbb, 0x80, 0, 0, 0};
        dc = (DecCase){"dOps box payload (11 bytes, BE)", dops, 11, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
        uint8_t junk[6] = {1, 2, 3, 4, 5, 6};
        dc = (DecCase){"garbage cookie", junk, 6, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
        dc = (DecCase){"no cookie, PrimeInfo.lead=312", NULL, 0, 1, 312, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
    }
    if (fmt == kAudioFormatFLAC && cLen >= 34) {
        // locate the 34-byte STREAMINFO: it starts with min/max blocksize (both == fpp for Apple's encoder)
        const uint8_t *si = NULL; uint16_t bs = (uint16_t)fpp;
        for (UInt32 i = 0; i + 34 <= cLen; i++) if (cookie[i] == (bs >> 8) && cookie[i + 1] == (bs & 0xff) && cookie[i + 2] == (bs >> 8) && cookie[i + 3] == (bs & 0xff)) { si = cookie + i; printf("  STREAMINFO located at cookie offset %u\n", (unsigned)i); break; }
        if (si) {
            dc = (DecCase){"raw STREAMINFO (34 bytes)", si, 34, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            uint8_t wc[42] = {'f', 'L', 'a', 'C', 0x80, 0, 0, 34}; memcpy(wc + 8, si, 34);
            dc = (DecCase){"'fLaC'+block hdr+STREAMINFO (42 B)", wc, 42, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            uint8_t dfla[42] = {0, 0, 0, 0, 0x80, 0, 0, 34}; memcpy(dfla + 8, si, 34);
            dc = (DecCase){"dfLa payload (ver/flags+block)", dfla, 42, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            dc = (DecCase){"block hdr+STREAMINFO (38 B)", wc + 4, 38, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            // what a host would build from a WebCodecs description ('fLaC' + metadata blocks): a whole dfLa box
            uint8_t box[50] = {0, 0, 0, 50, 'd', 'f', 'L', 'a', 0, 0, 0, 0, 0x80, 0, 0, 34}; memcpy(box + 16, si, 34);
            dc = (DecCase){"dfLa BOX rebuilt (size+type+payload)", box, 50, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            memset(box + 16 + 4, 0, 6); memset(box + 16 + 13, 0, 21); box[16 + 13] = si[13] & 0xf0; // zero min/max frame size, total samples, MD5
            dc = (DecCase){"dfLa BOX, sizes/total/MD5 zeroed", box, 50, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
            box[3] = 0; // wrong box size field
            dc = (DecCase){"dfLa BOX with size field = 0", box, 50, 0, 0, dfmt, 0, 0}; decode_case(fmt, fpp, &enc, &dc, NULL);
        }
    }
    free(enc.pk); free(enc.store); free(enc.offs);
}

int main(int argc, char **argv) {
    double secs = argc > 1 ? atof(argv[1]) : 20.0;
    make_signal(secs);
    run_codec(kAudioFormatMPEG4AAC, "AAC-LC", 128000, 0);
    run_codec(kAudioFormatOpus, "Opus", 96000, 0);
    run_codec(kAudioFormatFLAC, "FLAC", 0, 0);
    run_codec(kAudioFormatMPEG4AAC_HE, "HE-AAC v1", 64000, 0);
    run_codec(kAudioFormatAppleLossless, "ALAC", 0, 0);
    return 0;
}
