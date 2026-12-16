// acutil.h - AudioConverter helpers shared by the audio-sync probes (decode / encode to memory).
#ifndef ACUTIL_H
#define ACUTIL_H
#include <AudioToolbox/AudioToolbox.h>
#include <mach/mach_time.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *ac_fcc(UInt32 v, char *b) {
    b[0] = (char)(v >> 24); b[1] = (char)(v >> 16); b[2] = (char)(v >> 8); b[3] = (char)v; b[4] = 0;
    for (int i = 0; i < 4; i++) if (b[i] < 32 || b[i] > 126) { snprintf(b, 16, "%d", (int)v); break; }
    return b;
}
static const char *ac_err(OSStatus s) { static char b[4][16]; static int k; if (!s) return "ok"; return ac_fcc((UInt32)s, b[k++ & 3]); }

static void ac_hex(const char *label, const void *p, size_t n) {
    printf("%s (%zu bytes):", label, n);
    for (size_t i = 0; i < n && i < 96; i++) printf(" %02x", ((const uint8_t *)p)[i]);
    if (n > 96) printf(" ...");
    printf("\n");
}

static AudioStreamBasicDescription ac_pcm(Float64 rate, UInt32 ch, int isFloat, int bits, int planar) {
    AudioStreamBasicDescription p = {0};
    p.mFormatID = kAudioFormatLinearPCM; p.mSampleRate = rate; p.mChannelsPerFrame = ch;
    p.mFormatFlags = (isFloat ? kAudioFormatFlagIsFloat : kAudioFormatFlagIsSignedInteger) | kAudioFormatFlagIsPacked |
                     (planar ? kAudioFormatFlagIsNonInterleaved : 0);
    p.mBitsPerChannel = (UInt32)bits; p.mFramesPerPacket = 1;
    p.mBytesPerFrame = (UInt32)(bits / 8) * (planar ? 1 : ch); p.mBytesPerPacket = p.mBytesPerFrame;
    return p;
}

typedef struct { const uint8_t *data; UInt32 size; UInt32 frames; } AcPacket;

typedef struct {
    const AcPacket *pk; size_t n, next;
    AudioStreamPacketDescription desc[64];
    size_t per_call;            // packets handed over per input-proc call (<= 64)
    uint8_t *scratch; size_t scratch_cap;
    size_t calls; UInt32 max_requested, min_requested;
} AcPacketSource;

static OSStatus ac_packet_proc(AudioConverterRef c, UInt32 *ioN, AudioBufferList *io, AudioStreamPacketDescription **outDesc, void *ud) {
    (void)c; AcPacketSource *s = (AcPacketSource *)ud;
    s->calls++; if (*ioN > s->max_requested) s->max_requested = *ioN;
    if (s->min_requested == 0 || *ioN < s->min_requested) s->min_requested = *ioN;
    if (s->next >= s->n) { *ioN = 0; io->mBuffers[0].mData = NULL; io->mBuffers[0].mDataByteSize = 0; return noErr; }
    size_t k = s->per_call ? s->per_call : 1; if (k > 64) k = 64; if (k > s->n - s->next) k = s->n - s->next;
    if (k > *ioN) k = *ioN; if (k == 0) k = 1;
    size_t total = 0; for (size_t i = 0; i < k; i++) total += s->pk[s->next + i].size;
    if (total > s->scratch_cap) { s->scratch_cap = total * 2; s->scratch = (uint8_t *)realloc(s->scratch, s->scratch_cap); }
    size_t off = 0;
    for (size_t i = 0; i < k; i++) { const AcPacket *p = &s->pk[s->next + i];
        memcpy(s->scratch + off, p->data, p->size);
        s->desc[i].mStartOffset = (SInt64)off; s->desc[i].mDataByteSize = p->size; s->desc[i].mVariableFramesInPacket = 0;
        off += p->size; }
    io->mNumberBuffers = 1; io->mBuffers[0].mData = s->scratch; io->mBuffers[0].mDataByteSize = (UInt32)total;
    if (outDesc) *outDesc = s->desc;
    *ioN = (UInt32)k; s->next += k;
    return noErr;
}

// Decode every packet through an existing converter into one malloc'd PCM buffer.
// For planar output only channel 0 is kept in *out (frames are still counted correctly).
// Returns the last FillComplexBuffer status; *frames = total frames produced.
static OSStatus ac_decode_all(AudioConverterRef conv, const AudioStreamBasicDescription *out, const AcPacket *pk, size_t n,
                              void **outBuf, size_t *frames, size_t *fill_calls) {
    AcPacketSource src = {0}; src.pk = pk; src.n = n; src.per_call = 1;
    UInt32 ch = out->mChannelsPerFrame; int planar = (out->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    UInt32 bpf = out->mBytesPerFrame; UInt32 chunk = 4096;
    size_t cap = 1 << 20, used = 0; uint8_t *acc = (uint8_t *)malloc(cap);
    UInt32 nb = planar ? ch : 1;
    AudioBufferList *abl = (AudioBufferList *)calloc(1, sizeof(AudioBufferList) + sizeof(AudioBuffer) * nb);
    uint8_t **tmp = (uint8_t **)calloc(nb, sizeof(uint8_t *));
    for (UInt32 b = 0; b < nb; b++) tmp[b] = (uint8_t *)malloc(chunk * bpf);
    OSStatus st = noErr; size_t total = 0, calls = 0;
    for (;;) {
        abl->mNumberBuffers = nb;
        for (UInt32 b = 0; b < nb; b++) { abl->mBuffers[b].mNumberChannels = planar ? 1 : ch; abl->mBuffers[b].mData = tmp[b]; abl->mBuffers[b].mDataByteSize = chunk * bpf; }
        UInt32 io = chunk;
        st = AudioConverterFillComplexBuffer(conv, ac_packet_proc, &src, &io, abl, NULL);
        calls++;
        if (io) { size_t bytes = (size_t)io * bpf; if (used + bytes > cap) { while (used + bytes > cap) cap *= 2; acc = (uint8_t *)realloc(acc, cap); }
            memcpy(acc + used, tmp[0], bytes); used += bytes; total += io; }
        if (st != noErr || io == 0) break;
    }
    for (UInt32 b = 0; b < nb; b++) free(tmp[b]);
    free(tmp); free(abl); free(src.scratch);
    if (outBuf) *outBuf = acc; else free(acc);
    if (frames) *frames = total; if (fill_calls) *fill_calls = calls;
    return st;
}

// PCM source for encoding
typedef struct { const uint8_t *data; size_t frames, next; UInt32 bpf; size_t calls; UInt32 max_requested; } AcPcmSource;
static OSStatus ac_pcm_proc(AudioConverterRef c, UInt32 *ioN, AudioBufferList *io, AudioStreamPacketDescription **outDesc, void *ud) {
    (void)c; (void)outDesc; AcPcmSource *s = (AcPcmSource *)ud; s->calls++;
    if (*ioN > s->max_requested) s->max_requested = *ioN;
    size_t k = *ioN; if (k > s->frames - s->next) k = s->frames - s->next;
    io->mNumberBuffers = 1; io->mBuffers[0].mData = (void *)(s->data + s->next * s->bpf); io->mBuffers[0].mDataByteSize = (UInt32)(k * s->bpf);
    *ioN = (UInt32)k; s->next += k; return noErr;
}

typedef struct { AcPacket *pk; size_t n, cap; uint8_t *store; size_t store_len, store_cap; size_t *offs; } AcEncoded;

// Encode all PCM frames; packets are appended to enc (data pointers fixed up at the end).
static OSStatus ac_encode_all(AudioConverterRef conv, const AudioStreamBasicDescription *in, const void *pcm, size_t frames,
                              UInt32 default_fpp, AcEncoded *enc) {
    memset(enc, 0, sizeof *enc);
    AcPcmSource src = {(const uint8_t *)pcm, frames, 0, in->mBytesPerFrame, 0, 0};
    UInt32 maxPkt = 0, sz = sizeof maxPkt;
    if (AudioConverterGetProperty(conv, kAudioConverterPropertyMaximumOutputPacketSize, &sz, &maxPkt) || maxPkt == 0) maxPkt = 1 << 16;
    uint8_t *buf = (uint8_t *)malloc(maxPkt);
    OSStatus st = noErr;
    for (;;) {
        AudioBufferList abl; abl.mNumberBuffers = 1; abl.mBuffers[0].mNumberChannels = in->mChannelsPerFrame;
        abl.mBuffers[0].mData = buf; abl.mBuffers[0].mDataByteSize = maxPkt;
        AudioStreamPacketDescription d = {0}; UInt32 io = 1;
        st = AudioConverterFillComplexBuffer(conv, ac_pcm_proc, &src, &io, &abl, &d);
        if (io == 0 || st != noErr) break;
        UInt32 size = d.mDataByteSize ? d.mDataByteSize : abl.mBuffers[0].mDataByteSize;
        if (enc->n == enc->cap) { enc->cap = enc->cap ? enc->cap * 2 : 256; enc->pk = (AcPacket *)realloc(enc->pk, enc->cap * sizeof(AcPacket)); enc->offs = (size_t *)realloc(enc->offs, enc->cap * sizeof(size_t)); }
        if (enc->store_len + size > enc->store_cap) { enc->store_cap = (enc->store_len + size) * 2; enc->store = (uint8_t *)realloc(enc->store, enc->store_cap); }
        memcpy(enc->store + enc->store_len, (uint8_t *)abl.mBuffers[0].mData + d.mStartOffset, size);
        enc->offs[enc->n] = enc->store_len; enc->pk[enc->n].size = size;
        enc->pk[enc->n].frames = d.mVariableFramesInPacket ? d.mVariableFramesInPacket : default_fpp;
        enc->store_len += size; enc->n++;
    }
    for (size_t i = 0; i < enc->n; i++) enc->pk[i].data = enc->store + enc->offs[i];
    free(buf);
    return st;
}

static double ac_now_s(void) { static mach_timebase_info_data_t tb; if (!tb.denom) mach_timebase_info(&tb);
    return (double)mach_absolute_time() * tb.numer / tb.denom / 1e9; }
#endif
