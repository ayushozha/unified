#ifndef WASMER_MEDIA_APPLE_H
#define WASMER_MEDIA_APPLE_H

#include <CoreVideo/CoreVideo.h>
#include <IOSurface/IOSurface.h>
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Host-side API. The caller serializes calls on each session and runs codec
 * work on a worker. This header is independent of the guest's Wasm ABI. */
typedef enum {
    WMAppleOK,
    WMAppleInvalid,
    WMAppleUnsupported,
    WMAppleLimit,
    WMAppleWouldBlock,
    WMAppleKeyRequired,
    WMAppleDropped,
    WMAppleLost,
    WMAppleError,
} WMAppleStatus;

typedef struct {
    WMAppleStatus status;
    int32_t nativeStatus;
} WMAppleResult;

typedef enum {
    WMAppleHardwareDefault,
    WMApplePreferHardware,
    WMApplePreferSoftware,
    WMAppleRequireHardware,
} WMAppleHardware;

typedef enum {
    WMAppleH264 = 0x61766331, /* avc1 */
    WMAppleHEVC = 0x68766331, /* hvc1 */
} WMAppleVideoCodec;

typedef struct {
    WMAppleVideoCodec codec;
    uint32_t width, height;
    WMAppleHardware hardware;
    const uint8_t *description;
    size_t descriptionSize;
} WMAppleVideoDecoderConfig;

typedef struct {
    uint32_t width, height, reorderDepth;
    uint8_t bitDepth;
    uint8_t primaries, transfer, matrix;
    bool rangeKnown, fullRange, hardware;
} WMAppleVideoInfo;

typedef struct {
    const uint8_t *data;
    size_t size;
    int64_t timestamp, duration; /* microseconds, negative duration means unknown */
    uint64_t cookie;
    bool key, decodeOnly;
} WMAppleVideoInput;

typedef struct {
    CVPixelBufferRef buffer; /* caller releases with CVPixelBufferRelease */
    int64_t timestamp, duration;
    uint64_t cookie;
} WMAppleVideoOutput;

typedef struct WMAppleVideoDecoder WMAppleVideoDecoder;
WMAppleResult wmAppleVideoDecoderCreate(const WMAppleVideoDecoderConfig *, WMAppleVideoInfo *, WMAppleVideoDecoder **);
WMAppleResult wmAppleVideoDecoderDecode(WMAppleVideoDecoder *, const WMAppleVideoInput *);
WMAppleResult wmAppleVideoDecoderDrain(WMAppleVideoDecoder *);
WMAppleResult wmAppleVideoDecoderReset(WMAppleVideoDecoder *);
bool wmAppleVideoDecoderPop(WMAppleVideoDecoder *, WMAppleVideoOutput *);
size_t wmAppleVideoDecoderBufferedFrames(const WMAppleVideoDecoder *);

/* Tight native format (NV12 or P010). Null destination queries required size. */
WMAppleResult wmAppleVideoFrameCopy(CVPixelBufferRef, uint8_t *destination, size_t capacity,
    size_t *size, uint32_t strides[2], uint32_t *chromaOffset);
void wmAppleVideoDecoderDestroy(WMAppleVideoDecoder *);

/* Retain both the surface and its contents for a GPU texture lifetime. Each
 * successful retain needs a matching release when the final texture dies. */
IOSurfaceRef wmAppleRetainSurface(CVPixelBufferRef);
void wmAppleReleaseSurface(IOSurfaceRef);

typedef struct {
    void *texture;
    uint32_t width;
    uint32_t height;
} WMAppleMetalPlane;

/* Returns two retained MTLTextures over NV12's luma and chroma planes. On
 * success their shared lease calls releaseContext after the last release. */
bool wmAppleCreateMetalPlanes(CVPixelBufferRef, void *metalDevice,
    const void *context, void (*releaseContext)(const void *), WMAppleMetalPlane output[2]);

typedef struct {
    WMAppleVideoCodec codec;
    uint32_t width, height, bitrate, framerateMilli;
    WMAppleHardware hardware;
    bool realtime, allowReordering, tenBit;
} WMAppleVideoEncoderConfig;

typedef struct {
    CVPixelBufferRef buffer;
    int64_t timestamp, duration;
    uint64_t cookie;
    bool key;
} WMAppleEncodeInput;

typedef struct {
    WMAppleResult result;
    CFDataRef data, description; /* caller releases with CFRelease, if nonnull */
    int64_t timestamp, decodeTimestamp, duration;
    uint64_t cookie;
    bool key;
} WMAppleEncodedVideo;

typedef struct WMAppleVideoEncoder WMAppleVideoEncoder;
WMAppleResult wmAppleVideoEncoderCreate(const WMAppleVideoEncoderConfig *, WMAppleVideoEncoder **);
WMAppleResult wmAppleVideoEncoderEncode(WMAppleVideoEncoder *, const WMAppleEncodeInput *);
WMAppleResult wmAppleVideoEncoderSetRates(WMAppleVideoEncoder *, uint32_t bitrate, uint32_t framerateMilli);
WMAppleResult wmAppleVideoEncoderDrain(WMAppleVideoEncoder *);
WMAppleResult wmAppleVideoEncoderReset(WMAppleVideoEncoder *);
bool wmAppleVideoEncoderPop(WMAppleVideoEncoder *, WMAppleEncodedVideo *);
void wmAppleVideoEncoderDestroy(WMAppleVideoEncoder *);

typedef enum {
    WMAppleAACLC = 0x61616320, /* aac  */
    WMAppleOpus = 0x6f707573, /* opus */
} WMAppleAudioCodec;

typedef struct {
    WMAppleAudioCodec codec;
    uint32_t sampleRate, channelCount;
    const uint8_t *description;
    size_t descriptionSize;
    /* A value of UINT32_MAX reads the pre-skip from OpusHead. */
    uint32_t trimFrames;
} WMAppleAudioDecoderConfig;

typedef struct WMAppleAudioDecoder WMAppleAudioDecoder;
WMAppleResult wmAppleAudioDecoderCreate(const WMAppleAudioDecoderConfig *, WMAppleAudioDecoder **);
/* PCM is interleaved f32 at the configured rate, with no sample-rate conversion.
 * Pass space for one full packet (1024 AAC-LC or up to 5760 Opus frames).
 * The adapter reports the number of leading decoded frames it trimmed. */
WMAppleResult wmAppleAudioDecoderDecode(WMAppleAudioDecoder *, const uint8_t *data, size_t size,
    float *pcm, uint32_t frameCapacity, uint32_t *frames, uint32_t *trimmedFrames);
/* Reset clears priming on a seek. To restart at stream beginning, set startOfStream. */
WMAppleResult wmAppleAudioDecoderReset(WMAppleAudioDecoder *, bool startOfStream);
void wmAppleAudioDecoderDestroy(WMAppleAudioDecoder *);

typedef struct {
    WMAppleAudioCodec codec;
    uint32_t sampleRate, channelCount, bitrate;
    /* 0 selects the system default. Opus accepts 120 to 2880 samples per packet at 48 kHz. */
    uint32_t framesPerPacket;
} WMAppleAudioEncoderConfig;

typedef struct WMAppleAudioEncoder WMAppleAudioEncoder;
typedef struct {
    const uint8_t *data;
    size_t size;
    int64_t sampleOffset; /* relative to the first input frame, negative during priming */
    uint32_t frames;
} WMAppleAudioPacket;

/* Receives encoded packets synchronously on the host worker. The packet's
 * bytes are valid until the sink returns. Calls into the same encoder must
 * be made after the sink returns. */
typedef void (*WMAppleAudioPacketSink)(void *, const WMAppleAudioPacket *);
WMAppleResult wmAppleAudioEncoderCreate(const WMAppleAudioEncoderConfig *, WMAppleAudioEncoder **);
WMAppleResult wmAppleAudioEncoderPush(WMAppleAudioEncoder *, const float *, uint32_t frames, WMAppleAudioPacketSink, void *);
WMAppleResult wmAppleAudioEncoderDrain(WMAppleAudioEncoder *, WMAppleAudioPacketSink, void *);
WMAppleResult wmAppleAudioEncoderSetRate(WMAppleAudioEncoder *, uint32_t bitrate);
WMAppleResult wmAppleAudioEncoderReset(WMAppleAudioEncoder *);
CFDataRef wmAppleAudioEncoderCopyDecoderConfig(WMAppleAudioEncoder *, uint32_t *leadingFrames);
void wmAppleAudioEncoderDestroy(WMAppleAudioEncoder *);

#ifdef __cplusplus
}
#endif
#endif
