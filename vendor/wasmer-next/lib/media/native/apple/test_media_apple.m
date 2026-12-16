#include "media_apple.h"
#import <Metal/Metal.h>
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { Width = 128, Height = 128, FrameCount = 12 };

static void check(WMAppleResult result, const char *operation)
{
    if (result.status != WMAppleOK) {
        fprintf(stderr, "%s: status %d, native %d\n", operation, result.status, result.nativeStatus);
        exit(EXIT_FAILURE);
    }
}

static CVPixelBufferRef makeFrame(unsigned number)
{
    CVPixelBufferRef frame = NULL;
    assert(CVPixelBufferCreate(NULL, Width, Height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        NULL, &frame) == kCVReturnSuccess);
    assert(CVPixelBufferLockBaseAddress(frame, 0) == kCVReturnSuccess);
    for (size_t i = 0; i < CVPixelBufferGetPlaneCount(frame); ++i) {
        memset(CVPixelBufferGetBaseAddressOfPlane(frame, i), i == 0 ? 32 + number * 8 : 128,
            CVPixelBufferGetBytesPerRowOfPlane(frame, i) * CVPixelBufferGetHeightOfPlane(frame, i));
    }
    assert(CVPixelBufferUnlockBaseAddress(frame, 0) == kCVReturnSuccess);
    return frame;
}

static void noteMetalRelease(const void *context)
{
    ++*(unsigned *)context;
}

static void checkMetalPlanes(CVPixelBufferRef frame)
{
    @autoreleasepool {
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device.hasUnifiedMemory)
            return;
        unsigned released = 0;
        WMAppleMetalPlane planes[2];
        assert(wmAppleCreateMetalPlanes(frame, (__bridge void *)device, &released, noteMetalRelease, planes));
        __attribute__((objc_precise_lifetime)) id<MTLTexture> luma = (__bridge_transfer id<MTLTexture>)planes[0].texture;
        __attribute__((objc_precise_lifetime)) id<MTLTexture> chroma = (__bridge_transfer id<MTLTexture>)planes[1].texture;
        IOSurfaceRef surface = CVPixelBufferGetIOSurface(frame);
        assert(luma.iosurface == surface && chroma.iosurface == surface);
        assert(luma.iosurfacePlane == 0 && chroma.iosurfacePlane == 1);
        assert(luma.pixelFormat == MTLPixelFormatR8Unorm && chroma.pixelFormat == MTLPixelFormatRG8Unorm);
        assert(planes[0].width == Width && planes[0].height == Height);
        assert(planes[1].width == Width / 2 && planes[1].height == Height / 2);
        assert(released == 0);
        luma = nil;
        assert(released == 0);
        chroma = nil;
        assert(released == 1);
    }
}

static void roundtrip(WMAppleVideoCodec codec)
{
    WMAppleVideoEncoder *encoder;
    WMAppleVideoEncoderConfig encode = {
        .codec = codec, .width = Width, .height = Height,
        .bitrate = 600000, .framerateMilli = 30000, .allowReordering = true,
    };
    check(wmAppleVideoEncoderCreate(&encode, &encoder), "create video encoder");
    for (unsigned i = 0; i < FrameCount; ++i) {
        CVPixelBufferRef frame = makeFrame(i);
        WMAppleEncodeInput input = {
            .buffer = frame, .timestamp = i * 33333, .duration = 33333, .cookie = 1000 + i,
        };
        check(wmAppleVideoEncoderEncode(encoder, &input), "encode frame");
        CVPixelBufferRelease(frame);
    }
    check(wmAppleVideoEncoderSetRates(encoder, 500000, 29000), "set rates");
    check(wmAppleVideoEncoderDrain(encoder), "drain encoder");

    WMAppleVideoDecoder *decoder = NULL;
    WMAppleVideoInfo info;
    WMAppleEncodedVideo chunk;
    unsigned chunks = 0;
    bool observedReorder = false;
    int64_t lastTimestamp = -1;
    while (wmAppleVideoEncoderPop(encoder, &chunk)) {
        check(chunk.result, "encoded chunk");
        assert(chunk.data && chunk.description);
        assert(chunk.cookie == 1000 + (uint64_t)(chunk.timestamp / 33333));
        observedReorder |= chunk.timestamp < lastTimestamp;
        lastTimestamp = chunk.timestamp;
        if (!decoder) {
            assert(chunk.key);
            WMAppleVideoDecoderConfig decode = {
                .codec = codec, .width = Width - 1, .height = Height,
                .description = CFDataGetBytePtr(chunk.description),
                .descriptionSize = (size_t)CFDataGetLength(chunk.description),
            };
            assert(wmAppleVideoDecoderCreate(&decode, &info, &decoder).status == WMAppleInvalid);
            assert(!decoder);
            decode.width = Width;
            WMAppleResult open = wmAppleVideoDecoderCreate(&decode, &info, &decoder);
            if (open.status != WMAppleOK) {
                fprintf(stderr, "configuration %08x:", codec);
                for (size_t b = 0; b < decode.descriptionSize; ++b)
                    fprintf(stderr, " %02x", decode.description[b]);
                fputc('\n', stderr);
            }
            check(open, "create video decoder");
            assert(info.width == Width && info.height == Height && info.bitDepth == 8);
            WMAppleVideoInput delta = {
                .data = CFDataGetBytePtr(chunk.data),
                .size = (size_t)CFDataGetLength(chunk.data),
            };
            assert(wmAppleVideoDecoderDecode(decoder, &delta).status == WMAppleKeyRequired);
        }

        WMAppleVideoInput input = {
            .data = CFDataGetBytePtr(chunk.data), .size = (size_t)CFDataGetLength(chunk.data),
            .timestamp = chunk.timestamp, .duration = chunk.duration,
            .cookie = chunk.cookie, .key = chunk.key,
        };
        check(wmAppleVideoDecoderDecode(decoder, &input), "decode frame");
        CFRelease(chunk.data);
        CFRelease(chunk.description);
        ++chunks;
    }
    assert(chunks == FrameCount);
    check(wmAppleVideoEncoderReset(encoder), "reset encoder");
    wmAppleVideoEncoderDestroy(encoder);

    check(wmAppleVideoDecoderDrain(decoder), "drain decoder");
    WMAppleVideoOutput frame;
    IOSurfaceRef surface = NULL;
    unsigned frames = 0;
    while (wmAppleVideoDecoderPop(decoder, &frame)) {
        assert(frame.timestamp == frames * 33333 && frame.cookie == 1000 + frames);
        assert(CVPixelBufferGetWidth(frame.buffer) == Width && CVPixelBufferGetHeight(frame.buffer) == Height);
        assert(CVPixelBufferGetPlaneCount(frame.buffer) == 2);
        if (!surface) {
            checkMetalPlanes(frame.buffer);
            surface = wmAppleRetainSurface(frame.buffer);
        }
        CVPixelBufferRelease(frame.buffer);
        ++frames;
    }
    assert(frames == FrameCount);
    check(wmAppleVideoDecoderReset(decoder), "reset decoder");
    wmAppleVideoDecoderDestroy(decoder);
    assert(surface && IOSurfaceGetWidth(surface) == Width && IOSurfaceGetHeight(surface) == Height);
    wmAppleReleaseSurface(surface);
    printf("%s encoded and decoded %u frames (hardware decode %d, reordered input %d, depth %u)\n",
        codec == WMAppleH264 ? "H.264" : "HEVC", frames, info.hardware, observedReorder, info.reorderDepth);
}

enum { AudioFrames = 5760, AudioRate = 48000, AudioChannels = 2 };

typedef struct {
    WMAppleAudioDecoder *decoder;
    uint32_t decoded, trimmed, packets, encoded;
    int64_t lastEnd;
    float peak;
} AudioRoundtrip;

static void decodeAudioPacket(void *context, const WMAppleAudioPacket *packet)
{
    AudioRoundtrip *test = context;
    if (test->packets)
        assert(packet->sampleOffset == test->lastEnd);
    test->lastEnd = packet->sampleOffset + packet->frames;
    test->encoded += packet->frames;
    ++test->packets;

    float samples[AudioFrames * AudioChannels];
    uint32_t count, trimmed;
    check(wmAppleAudioDecoderDecode(test->decoder, packet->data, packet->size, samples,
        AudioFrames, &count, &trimmed), "decode audio packet");
    test->decoded += count;
    test->trimmed += trimmed;
    for (size_t i = 0; i < (size_t)count * AudioChannels; ++i)
        test->peak = fmaxf(test->peak, fabsf(samples[i]));
}

static void roundtripAudio(WMAppleAudioCodec codec)
{
    WMAppleAudioEncoder *encoder;
    WMAppleAudioEncoderConfig encode = {
        .codec = codec, .sampleRate = AudioRate, .channelCount = AudioChannels, .bitrate = 128000,
    };
    check(wmAppleAudioEncoderCreate(&encode, &encoder), "create audio encoder");
    uint32_t prime;
    CFDataRef description = wmAppleAudioEncoderCopyDecoderConfig(encoder, &prime);
    assert(description && prime);
    AudioRoundtrip test = {0};
    WMAppleAudioDecoderConfig decode = {
        .codec = codec, .sampleRate = AudioRate, .channelCount = AudioChannels,
        .description = CFDataGetBytePtr(description), .descriptionSize = (size_t)CFDataGetLength(description),
        .trimFrames = codec == WMAppleOpus ? UINT32_MAX : prime,
    };
    check(wmAppleAudioDecoderCreate(&decode, &test.decoder), "create audio decoder");
    CFRelease(description);

    float samples[AudioFrames * AudioChannels];
    for (unsigned i = 0; i < AudioFrames; ++i) {
        float value = sinf(i * (2 * (float)M_PI * 1000 / AudioRate)) * 0.25f;
        samples[i * 2] = samples[i * 2 + 1] = value;
    }
    for (unsigned i = 0; i < 4; ++i) {
        check(wmAppleAudioEncoderPush(encoder, samples, AudioFrames, decodeAudioPacket, &test), "push PCM");
    }
    check(wmAppleAudioEncoderDrain(encoder, decodeAudioPacket, &test), "drain audio encoder");
    assert(test.encoded - test.decoded == test.trimmed && test.trimmed == prime);
    assert(test.decoded >= 4 * AudioFrames && test.peak > 0.05f);
    printf("%s encoded %u packets and decoded %u PCM frames (trimmed %u)\n",
        codec == WMAppleAACLC ? "AAC-LC" : "Opus", test.packets, test.decoded, test.trimmed);
    check(wmAppleAudioDecoderReset(test.decoder, false), "seek audio decoder");
    check(wmAppleAudioEncoderReset(encoder), "reset audio encoder");
    wmAppleAudioDecoderDestroy(test.decoder);
    wmAppleAudioEncoderDestroy(encoder);
}

static void writeFixture(const char *path)
{
    WMAppleVideoEncoder *encoder;
    WMAppleVideoEncoderConfig config = {
        .codec = WMAppleH264, .width = Width, .height = Height,
        .bitrate = 600000, .framerateMilli = 30000,
    };
    check(wmAppleVideoEncoderCreate(&config, &encoder), "create fixture encoder");
    CVPixelBufferRef frame = makeFrame(4);
    WMAppleEncodeInput input = {.buffer = frame, .duration = 33333, .key = true};
    check(wmAppleVideoEncoderEncode(encoder, &input), "encode fixture");
    CVPixelBufferRelease(frame);
    check(wmAppleVideoEncoderDrain(encoder), "drain fixture");
    WMAppleEncodedVideo chunk;
    assert(wmAppleVideoEncoderPop(encoder, &chunk));
    check(chunk.result, "fixture chunk");
    assert(chunk.data && chunk.description && chunk.key);
    FILE *file = fopen(path, "wb");
    assert(file);
    uint32_t configSize = (uint32_t)CFDataGetLength(chunk.description);
    uint8_t length[4] = {(uint8_t)configSize, (uint8_t)(configSize >> 8),
        (uint8_t)(configSize >> 16), (uint8_t)(configSize >> 24)};
    assert(fwrite(length, 1, sizeof(length), file) == sizeof(length));
    assert(fwrite(CFDataGetBytePtr(chunk.description), 1, configSize, file) == configSize);
    size_t dataSize = (size_t)CFDataGetLength(chunk.data);
    assert(fwrite(CFDataGetBytePtr(chunk.data), 1, dataSize, file) == dataSize);
    assert(fclose(file) == 0);
    CFRelease(chunk.description);
    CFRelease(chunk.data);
    wmAppleVideoEncoderDestroy(encoder);
}

int main(int argc, char **argv)
{
    if (argc == 2) {
        writeFixture(argv[1]);
        return 0;
    }
    roundtrip(WMAppleH264);
    roundtrip(WMAppleHEVC);
    roundtripAudio(WMAppleAACLC);
    roundtripAudio(WMAppleOpus);
    return 0;
}
