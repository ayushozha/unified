// p5_mp3_decode.c - there is no system MP3 encoder, so this probe reads an MP3 file that
// ships with macOS (passed as argv[1], opened read-only), splits it into MPEG audio frames
// with its own header parser, and decodes them with AudioConverter ('.mp3'). Memory only.
#include "acutil.h"
#include <math.h>

static const int kBr1[16] = {0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0};   // MPEG1 L3
static const int kBr2[16] = {0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0};      // MPEG2/2.5 L3
static const int kSr[4][3] = {{11025, 12000, 8000}, {0, 0, 0}, {22050, 24000, 16000}, {44100, 48000, 32000}}; // by version id

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    FILE *fp = fopen(argv[1], "rb"); if (!fp) { perror("open"); return 1; }
    fseek(fp, 0, SEEK_END); size_t len = (size_t)ftell(fp); fseek(fp, 0, SEEK_SET);
    uint8_t *d = (uint8_t *)malloc(len); fread(d, 1, len, fp); fclose(fp);
    size_t o = 0;
    if (len > 10 && !memcmp(d, "ID3", 3)) { size_t tag = ((size_t)(d[6] & 0x7f) << 21) | ((d[7] & 0x7f) << 14) | ((d[8] & 0x7f) << 7) | (d[9] & 0x7f); o = 10 + tag; printf("ID3v2 tag skipped: %zu bytes\n", o); }
    AcPacket *pk = (AcPacket *)calloc(len / 24 + 16, sizeof(AcPacket)); size_t n = 0; int sr = 0, ch = 0, spf = 0, ver = 0; int xing = 0;
    while (o + 4 <= len) {
        if (d[o] != 0xff || (d[o + 1] & 0xe0) != 0xe0) { o++; continue; }
        int v = (d[o + 1] >> 3) & 3, layer = (d[o + 1] >> 1) & 3, bri = d[o + 2] >> 4, sri = (d[o + 2] >> 2) & 3, pad = (d[o + 2] >> 1) & 1, mode = d[o + 3] >> 6;
        if (v == 1 || layer != 1 || bri == 0 || bri == 15 || sri == 3) { o++; continue; }
        int rate = kSr[v][sri], br = (v == 3 ? kBr1[bri] : kBr2[bri]) * 1000, s = v == 3 ? 1152 : 576;
        size_t fl = (size_t)((v == 3 ? 144 : 72) * br / rate + pad);
        if (o + fl > len) break;
        if (n == 0) { sr = rate; ch = mode == 3 ? 1 : 2; spf = s; ver = v;
            size_t side = (v == 3) ? (mode == 3 ? 17 : 32) : (mode == 3 ? 9 : 17);
            if (!memcmp(d + o + 4 + side, "Xing", 4) || !memcmp(d + o + 4 + side, "Info", 4)) xing = 1; }
        pk[n].data = d + o; pk[n].size = (UInt32)fl; pk[n].frames = (UInt32)s; n++; o += fl;
    }
    printf("MPEG version id=%d (3=MPEG-1) Layer III, %d Hz, %d ch, %d frames/packet, packets=%zu, first frame is Xing/Info header: %s\n", ver, sr, ch, spf, n, xing ? "yes" : "no");
    if (xing) { // LAME tag: encoder delay/padding live at offset 141 from the Xing tag start (3 bytes: 12 bits delay, 12 bits padding)
        size_t side = (ver == 3) ? (ch == 1 ? 17 : 32) : (ch == 1 ? 9 : 17); const uint8_t *x = pk[0].data + 4 + side;
        printf("  tag id '%.4s' encoder string '%.9s' delay=%u padding=%u (LAME tag fields)\n", x, x + 120, (unsigned)((x[141] << 4) | (x[142] >> 4)), (unsigned)(((x[142] & 15) << 8) | x[143])); }
    AudioStreamBasicDescription in = {0}; in.mFormatID = kAudioFormatMPEGLayer3; in.mSampleRate = sr; in.mChannelsPerFrame = (UInt32)ch; in.mFramesPerPacket = (UInt32)spf;
    AudioStreamBasicDescription out = ac_pcm(sr, (UInt32)ch, 1, 32, 0);
    AudioConverterRef c = NULL; OSStatus st = AudioConverterNew(&in, &out, &c); printf("AudioConverterNew('.mp3' -> f32) = %s\n", ac_err(st)); if (st) return 1;
    AudioConverterPrimeInfo pi = {0}; UInt32 sz = sizeof pi; st = AudioConverterGetProperty(c, kAudioConverterPrimeInfo, &sz, &pi);
    printf("decoder kAudioConverterPrimeInfo: %s leading=%u trailing=%u\n", ac_err(st), (unsigned)pi.leadingFrames, (unsigned)pi.trailingFrames);
    void *pcm = NULL; size_t frames = 0, calls = 0; double t0 = ac_now_s(); st = ac_decode_all(c, &out, pk, n, &pcm, &frames, &calls); double t1 = ac_now_s();
    long first = -1; double peak = 0; for (size_t i = 0; i < frames; i++) { double v = fabs(((float *)pcm)[i * ch]); if (v > peak) peak = v; if (first < 0 && v > 1e-4) first = (long)i; }
    printf("decode=%s framesOut=%zu packets*spf=%zu diff=%ld firstNonSilent=%ld peak=%.3f duration=%.2f s, %.0fx realtime\n", ac_err(st), frames, n * (size_t)spf, (long)frames - (long)(n * (size_t)spf), first, peak, (double)frames / sr, ((double)frames / sr) / (t1 - t0));
    AudioConverterDispose(c); free(pcm);
    return 0;
}
