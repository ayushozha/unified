#include "media_apple.h"
#include <AudioToolbox/AudioToolbox.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

enum {
    AACFramesPerPacket = 1024,
    MaxOpusFrames = 5760,
    MaxAudioInputFrames = 8192,
    MaxAudioPacketBytes = 64 * 1024,
    MaxAudioOutputPackets = 128,
    NeedMoreInput = 0x776d6174,
};

struct WMAppleAudioDecoder {
    AudioConverterRef converter;
    WMAppleAudioCodec codec;
    uint32_t channels, initialTrim, trim;
    float gain;
    AudioStreamPacketDescription packetDescription;
    uint8_t packet[MaxAudioPacketBytes];
};

struct WMAppleAudioEncoder {
    AudioConverterRef converter;
    WMAppleAudioEncoderConfig config;
    uint8_t *packet;
    float *pcm;
    uint32_t packetCapacity, packetFrames, priming;
    int64_t sampleOffset;
    bool drained;
};

static WMAppleResult result(WMAppleStatus status, OSStatus osStatus)
{
    return (WMAppleResult){status, osStatus};
}

static WMAppleResult configureResult(OSStatus status)
{
    if (status == noErr)
        return result(WMAppleOK, status);
    if (status == kAudioConverterErr_FormatNotSupported || status == kAudioConverterErr_OperationNotSupported ||
        status == kAudioConverterErr_PropertyNotSupported)
        return result(WMAppleUnsupported, status);
    return result(WMAppleError, status);
}

static bool audioConfigValid(WMAppleAudioCodec codec, uint32_t rate, uint32_t channels)
{
    if (channels < 1 || channels > 2)
        return false;
    return codec == WMAppleOpus ? rate == 48000 : rate >= 7350 && rate <= 96000;
}

static AudioStreamBasicDescription pcmDescription(uint32_t rate, uint32_t channels)
{
    return (AudioStreamBasicDescription){
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = (UInt32)sizeof(float) * channels,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = (UInt32)sizeof(float) * channels,
        .mChannelsPerFrame = channels,
        .mBitsPerChannel = (UInt32)sizeof(float) * 8,
    };
}

static bool parseAACConfig(const WMAppleAudioDecoderConfig *config, uint8_t esds[27])
{
    static const uint32_t rates[] = {
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
    };
    if (!config->description || config->descriptionSize != 2)
        return false;
    const uint8_t *asc = config->description;
    unsigned index = (asc[0] & 7) * 2 + (asc[1] >> 7);
    if (asc[0] >> 3 != 2 || index >= sizeof(rates) / sizeof(*rates) ||
        rates[index] != config->sampleRate || ((asc[1] >> 3) & 15) != config->channelCount ||
        (asc[1] & 7) != 0)
        return false;
    const uint8_t descriptor[27] = {
        3, 25, 0, 0, 0,
        4, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        5, 2, asc[0], asc[1],
        6, 1, 2,
    };
    memcpy(esds, descriptor, sizeof(descriptor));
    return true;
}

static bool parseOpusConfig(const WMAppleAudioDecoderConfig *config, uint32_t *preSkip, float *gain)
{
    if (!config->descriptionSize)
        return true;
    const uint8_t *head = config->description;
    if (!head || config->descriptionSize != 19 || memcmp(head, "OpusHead", 8) ||
        head[8] != 1 || head[9] != config->channelCount || head[18] != 0)
        return false;
    *preSkip = head[10] | (unsigned)head[11] << 8;
    uint32_t gainBits = head[16] | (unsigned)head[17] << 8;
    int32_t gainQ8 = gainBits < 0x8000 ? (int32_t)gainBits : (int32_t)gainBits - 0x10000;
    *gain = powf(10.0f, gainQ8 / (20.0f * 256.0f));
    return true;
}

static OSStatus disableOpusPriming(AudioConverterRef converter)
{
    AudioConverterPrimeInfo prime = {0};
    return AudioConverterSetProperty(converter, kAudioConverterPrimeInfo, sizeof(prime), &prime);
}

WMAppleResult wmAppleAudioDecoderCreate(const WMAppleAudioDecoderConfig *config, WMAppleAudioDecoder **output)
{
    if (!config || !output)
        return result(WMAppleInvalid, 0);
    *output = NULL;
    if (config->codec != WMAppleAACLC && config->codec != WMAppleOpus)
        return result(WMAppleUnsupported, 0);
    if (!audioConfigValid(config->codec, config->sampleRate, config->channelCount) ||
        (config->trimFrames != UINT32_MAX && config->trimFrames > config->sampleRate * 2))
        return result(WMAppleInvalid, 0);

    uint8_t esds[27];
    const uint8_t *cookie = config->description;
    uint32_t cookieSize;
    uint32_t preSkip = 0;
    float gain = 1.0f;
    if (config->codec == WMAppleAACLC) {
        if (!parseAACConfig(config, esds))
            return result(WMAppleInvalid, 0);
        cookie = esds;
        cookieSize = sizeof(esds);
    } else {
        if (!parseOpusConfig(config, &preSkip, &gain))
            return result(WMAppleInvalid, 0);
        cookieSize = (uint32_t)config->descriptionSize;
    }

    WMAppleAudioDecoder *decoder = calloc(1, sizeof(*decoder));
    if (!decoder)
        return result(WMAppleLimit, 0);
    decoder->codec = config->codec;
    decoder->channels = config->channelCount;
    decoder->gain = gain;
    decoder->trim = decoder->initialTrim = config->trimFrames == UINT32_MAX ? preSkip : config->trimFrames;
    AudioStreamBasicDescription compressed = {
        .mSampleRate = config->sampleRate,
        .mFormatID = config->codec,
        .mChannelsPerFrame = config->channelCount,
        .mFramesPerPacket = config->codec == WMAppleAACLC ? AACFramesPerPacket : 0,
    };
    AudioStreamBasicDescription pcm = pcmDescription(config->sampleRate, config->channelCount);
    OSStatus status = AudioConverterNew(&compressed, &pcm, &decoder->converter);
    if (!status && cookieSize)
        status = AudioConverterSetProperty(decoder->converter, kAudioConverterDecompressionMagicCookie,
                                           cookieSize, cookie);
    if (!status && config->codec == WMAppleOpus)
        status = disableOpusPriming(decoder->converter);
    if (status) {
        wmAppleAudioDecoderDestroy(decoder);
        return configureResult(status);
    }
    *output = decoder;
    return result(WMAppleOK, 0);
}

typedef struct {
    WMAppleAudioDecoder *decoder;
    const uint8_t *data;
    uint32_t size;
    bool submitted;
} PacketSource;

static OSStatus providePacket(AudioConverterRef converter, UInt32 *count, AudioBufferList *buffers,
                              AudioStreamPacketDescription **description, void *context)
{
    (void)converter;
    PacketSource *source = context;
    buffers->mNumberBuffers = 1;
    buffers->mBuffers[0] = (AudioBuffer){.mNumberChannels = source->decoder->channels};
    if (source->submitted || !*count) {
        *count = 0;
        return NeedMoreInput;
    }
    source->submitted = true;
    *count = 1;
    /* AudioConverter may keep the input until the next callback. */
    memcpy(source->decoder->packet, source->data, source->size);
    buffers->mBuffers[0] = (AudioBuffer){source->decoder->channels, source->size, source->decoder->packet};
    source->decoder->packetDescription = (AudioStreamPacketDescription){.mDataByteSize = source->size};
    if (description)
        *description = &source->decoder->packetDescription;
    return noErr;
}

WMAppleResult wmAppleAudioDecoderDecode(WMAppleAudioDecoder *decoder, const uint8_t *data, size_t size,
    float *pcm, uint32_t frameCapacity, uint32_t *frames, uint32_t *trimmedFrames)
{
    if (!decoder || !data || !size || !pcm || !frames || !trimmedFrames)
        return result(WMAppleInvalid, 0);
    *frames = *trimmedFrames = 0;
    if (size > MaxAudioPacketBytes)
        return result(WMAppleLimit, 0);
    UInt32 count = decoder->codec == WMAppleAACLC ? AACFramesPerPacket : MaxOpusFrames;
    if (frameCapacity < count)
        return result(WMAppleWouldBlock, 0);
    PacketSource source = {
        .decoder = decoder,
        .data = data,
        .size = (uint32_t)size,
    };
    AudioBufferList buffers = {
        .mNumberBuffers = 1,
        .mBuffers = {{decoder->channels, count * decoder->channels * sizeof(float), pcm}},
    };
    OSStatus status = AudioConverterFillComplexBuffer(decoder->converter, providePacket, &source,
                                                       &count, &buffers, NULL);
    if (status && status != NeedMoreInput)
        return result(WMAppleDropped, status);
    if (!source.submitted || count > frameCapacity)
        return result(WMAppleError, status);
    uint32_t trim = count < decoder->trim ? count : decoder->trim;
    decoder->trim -= trim;
    *frames = count - trim;
    *trimmedFrames = trim;
    size_t samples = *frames * decoder->channels;
    if (trim)
        memmove(pcm, pcm + trim * decoder->channels, samples * sizeof(float));
    if (decoder->gain != 1.0f) {
        for (size_t i = 0; i < samples; ++i)
            pcm[i] *= decoder->gain;
    }
    return result(WMAppleOK, 0);
}

WMAppleResult wmAppleAudioDecoderReset(WMAppleAudioDecoder *decoder, bool startOfStream)
{
    if (!decoder)
        return result(WMAppleInvalid, 0);
    OSStatus status = AudioConverterReset(decoder->converter);
    if (!status && decoder->codec == WMAppleOpus)
        status = disableOpusPriming(decoder->converter);
    if (status)
        return result(WMAppleError, status);
    decoder->trim = startOfStream ? decoder->initialTrim : 0;
    return result(WMAppleOK, 0);
}

void wmAppleAudioDecoderDestroy(WMAppleAudioDecoder *decoder)
{
    if (decoder) {
        if (decoder->converter)
            AudioConverterDispose(decoder->converter);
        free(decoder);
    }
}

static bool opusPacketFrames(uint32_t frames)
{
    return frames == 0 || frames == 120 || frames == 240 || frames == 480 ||
           frames == 960 || frames == 1920 || frames == 2880;
}

WMAppleResult wmAppleAudioEncoderCreate(const WMAppleAudioEncoderConfig *config, WMAppleAudioEncoder **output)
{
    if (!config || !output)
        return result(WMAppleInvalid, 0);
    *output = NULL;
    if (config->codec != WMAppleAACLC && config->codec != WMAppleOpus)
        return result(WMAppleUnsupported, 0);
    if (!audioConfigValid(config->codec, config->sampleRate, config->channelCount) || !config->bitrate ||
        (config->codec == WMAppleAACLC && config->framesPerPacket && config->framesPerPacket != AACFramesPerPacket) ||
        (config->codec == WMAppleOpus && !opusPacketFrames(config->framesPerPacket)))
        return result(WMAppleInvalid, 0);
    WMAppleAudioEncoder *encoder = calloc(1, sizeof(*encoder));
    if (!encoder)
        return result(WMAppleLimit, 0);
    encoder->config = *config;

    AudioStreamBasicDescription pcm = pcmDescription(config->sampleRate, config->channelCount);
    AudioStreamBasicDescription compressed = {
        .mFormatID = config->codec,
        .mSampleRate = config->sampleRate,
        .mChannelsPerFrame = config->channelCount,
        .mFramesPerPacket = config->framesPerPacket,
    };
    OSStatus status = AudioConverterNew(&pcm, &compressed, &encoder->converter);
    if (!status)
        status = AudioConverterSetProperty(encoder->converter, kAudioConverterEncodeBitRate,
                                           sizeof(config->bitrate), &config->bitrate);
    UInt32 propertySize = sizeof(compressed);
    if (!status)
        status = AudioConverterGetProperty(encoder->converter, kAudioConverterCurrentOutputStreamDescription,
                                           &propertySize, &compressed);
    if (!status && (compressed.mFormatID != (UInt32)config->codec || compressed.mSampleRate != config->sampleRate ||
        compressed.mChannelsPerFrame != config->channelCount || !compressed.mFramesPerPacket ||
        (config->framesPerPacket && config->framesPerPacket != compressed.mFramesPerPacket)))
        status = kAudioConverterErr_FormatNotSupported;
    AudioConverterPrimeInfo prime = {0};
    propertySize = sizeof(prime);
    if (!status)
        status = AudioConverterGetProperty(encoder->converter, kAudioConverterPrimeInfo, &propertySize, &prime);
    propertySize = sizeof(encoder->packetCapacity);
    if (!status)
        status = AudioConverterGetProperty(encoder->converter, kAudioConverterPropertyMaximumOutputPacketSize,
                                           &propertySize, &encoder->packetCapacity);
    if (status) {
        wmAppleAudioEncoderDestroy(encoder);
        return configureResult(status);
    }
    if (!encoder->packetCapacity || encoder->packetCapacity > MaxAudioPacketBytes || prime.leadingFrames > UINT16_MAX) {
        wmAppleAudioEncoderDestroy(encoder);
        return result(WMAppleLimit, 0);
    }
    encoder->packet = malloc(encoder->packetCapacity);
    encoder->pcm = malloc(MaxAudioInputFrames * config->channelCount * sizeof(float));
    if (!encoder->packet || !encoder->pcm) {
        wmAppleAudioEncoderDestroy(encoder);
        return result(WMAppleLimit, 0);
    }
    encoder->packetFrames = compressed.mFramesPerPacket;
    encoder->priming = prime.leadingFrames;
    encoder->sampleOffset = -(int64_t)encoder->priming;
    *output = encoder;
    return result(WMAppleOK, 0);
}

typedef struct {
    const float *samples;
    float *scratch;
    uint32_t remaining, channels;
    bool endOfStream;
} PCMSource;

static OSStatus providePCM(AudioConverterRef converter, UInt32 *count, AudioBufferList *buffers,
                           AudioStreamPacketDescription **description, void *context)
{
    (void)converter;
    if (description)
        *description = NULL;
    PCMSource *source = context;
    if (*count > source->remaining)
        *count = source->remaining;
    size_t samples = *count * source->channels;
    buffers->mNumberBuffers = 1;
    buffers->mBuffers[0] = (AudioBuffer){source->channels, 0, NULL};
    if (!samples)
        return source->endOfStream ? noErr : NeedMoreInput;
    memcpy(source->scratch, source->samples, samples * sizeof(float));
    buffers->mBuffers[0].mData = source->scratch;
    buffers->mBuffers[0].mDataByteSize = (UInt32)(samples * sizeof(float));
    source->samples += samples;
    source->remaining -= *count;
    return noErr;
}

static WMAppleResult encodePackets(WMAppleAudioEncoder *encoder, PCMSource *source,
                                   WMAppleAudioPacketSink sink, void *context)
{
    for (unsigned i = 0; i < MaxAudioOutputPackets; ++i) {
        AudioBufferList buffer = {
            .mNumberBuffers = 1,
            .mBuffers = {{encoder->config.channelCount, encoder->packetCapacity, encoder->packet}},
        };
        AudioStreamPacketDescription packet = {0};
        UInt32 count = 1;
        OSStatus status = AudioConverterFillComplexBuffer(encoder->converter, providePCM, source,
                                                           &count, &buffer, &packet);
        if (status && status != NeedMoreInput)
            return result(WMAppleError, status);
        if (!count)
            return result(source->remaining ? WMAppleError : WMAppleOK, 0);
        uint32_t frames = packet.mVariableFramesInPacket ? packet.mVariableFramesInPacket : encoder->packetFrames;
        if (count != 1 || packet.mStartOffset < 0 || (uint64_t)packet.mStartOffset > encoder->packetCapacity ||
            !packet.mDataByteSize || packet.mDataByteSize > encoder->packetCapacity - (size_t)packet.mStartOffset ||
            encoder->sampleOffset > INT64_MAX - frames)
            return result(WMAppleError, 0);
        WMAppleAudioPacket output = {encoder->packet + packet.mStartOffset, packet.mDataByteSize,
                                     encoder->sampleOffset, frames};
        encoder->sampleOffset += frames;
        sink(context, &output);
    }
    return result(WMAppleLimit, 0);
}

WMAppleResult wmAppleAudioEncoderPush(WMAppleAudioEncoder *encoder, const float *samples, uint32_t frames,
    WMAppleAudioPacketSink sink, void *context)
{
    if (!encoder || !samples || !frames || !sink || encoder->drained)
        return result(WMAppleInvalid, 0);
    if (frames > MaxAudioInputFrames)
        return result(WMAppleLimit, 0);
    PCMSource source = {.samples = samples, .scratch = encoder->pcm, .remaining = frames,
                        .channels = encoder->config.channelCount};
    return encodePackets(encoder, &source, sink, context);
}

WMAppleResult wmAppleAudioEncoderDrain(WMAppleAudioEncoder *encoder, WMAppleAudioPacketSink sink, void *context)
{
    if (!encoder || !sink)
        return result(WMAppleInvalid, 0);
    if (encoder->drained)
        return result(WMAppleOK, 0);
    PCMSource source = {.channels = encoder->config.channelCount, .endOfStream = true};
    WMAppleResult outcome = encodePackets(encoder, &source, sink, context);
    encoder->drained = true;
    return outcome;
}

WMAppleResult wmAppleAudioEncoderSetRate(WMAppleAudioEncoder *encoder, uint32_t bitrate)
{
    if (!encoder || !bitrate)
        return result(WMAppleInvalid, 0);
    OSStatus status = AudioConverterSetProperty(encoder->converter, kAudioConverterEncodeBitRate, sizeof(bitrate), &bitrate);
    if (!status)
        encoder->config.bitrate = bitrate;
    return configureResult(status);
}

WMAppleResult wmAppleAudioEncoderReset(WMAppleAudioEncoder *encoder)
{
    if (!encoder)
        return result(WMAppleInvalid, 0);
    OSStatus status = AudioConverterReset(encoder->converter);
    if (status)
        return result(WMAppleError, status);
    encoder->sampleOffset = -(int64_t)encoder->priming;
    encoder->drained = false;
    return result(WMAppleOK, 0);
}

CFDataRef wmAppleAudioEncoderCopyDecoderConfig(WMAppleAudioEncoder *encoder, uint32_t *leadingFrames)
{
    if (!encoder || !leadingFrames)
        return NULL;
    *leadingFrames = encoder->priming;
    if (encoder->config.codec == WMAppleOpus) {
        const uint8_t head[19] = {
            'O', 'p', 'u', 's', 'H', 'e', 'a', 'd', 1, (uint8_t)encoder->config.channelCount,
            (uint8_t)encoder->priming, (uint8_t)(encoder->priming >> 8), 0x80, 0xbb, 0, 0, 0, 0, 0,
        };
        return CFDataCreate(NULL, head, sizeof(head));
    }

    /* AudioConverter exposes an ES_Descriptor. For the AAC-LC subset accepted
     * here the two-byte ASC follows directly from the negotiated stream. */
    static const uint32_t rates[] = {
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
    };
    for (size_t i = 0; i < sizeof(rates) / sizeof(*rates); ++i) {
        if (rates[i] == encoder->config.sampleRate) {
            uint8_t asc[2] = {
                (uint8_t)((2 << 3) | (i >> 1)),
                (uint8_t)(((i & 1) << 7) | (encoder->config.channelCount << 3)),
            };
            return CFDataCreate(NULL, asc, sizeof(asc));
        }
    }
    return NULL;
}

void wmAppleAudioEncoderDestroy(WMAppleAudioEncoder *encoder)
{
    if (encoder) {
        if (encoder->converter)
            AudioConverterDispose(encoder->converter);
        free(encoder->packet);
        free(encoder->pcm);
        free(encoder);
    }
}
