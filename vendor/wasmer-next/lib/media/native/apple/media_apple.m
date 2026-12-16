#include "media_apple.h"
#include "bitstream.h"
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <VideoToolbox/VideoToolbox.h>
#include <objc/runtime.h>
#include <pthread.h>

enum {
    MaxDescription = 64 * 1024,
    MaxAccessUnit = 16 * 1024 * 1024,
    MaxParameterSets = 128,
    MaxDecodedFrames = 24,
    MaxDecodedBytes = 192 * 1024 * 1024,
    MaxEncodedFrames = 48,
    MaxEncodedBytes = 64 * 1024 * 1024,
};

static WMAppleResult result(WMAppleStatus status, OSStatus nativeStatus)
{
    return (WMAppleResult){status, nativeStatus};
}

static WMAppleResult runtimeResult(OSStatus status)
{
    switch (status) {
    case noErr:
        return result(WMAppleOK, status);
    case kVTInvalidSessionErr:
    case kVTVideoDecoderMalfunctionErr:
    case kVTVideoDecoderNotAvailableNowErr:
    case kVTVideoEncoderMalfunctionErr:
    case kVTVideoEncoderNotAvailableNowErr:
        return result(WMAppleLost, status);
    case kVTVideoDecoderBadDataErr:
    case kVTVideoDecoderReferenceMissingErr:
        return result(WMAppleDropped, status);
    default:
        return result(WMAppleError, status);
    }
}

static WMAppleResult configureResult(OSStatus status)
{
    switch (status) {
    case kVTVideoDecoderUnsupportedDataFormatErr:
    case kVTCouldNotFindVideoDecoderErr:
    case kVTCouldNotFindVideoEncoderErr:
    case kVTPropertyNotSupportedErr:
        return result(WMAppleUnsupported, status);
    default:
        return runtimeResult(status);
    }
}

static CMTime timeUS(int64_t us)
{
    return CMTimeMake(us, 1000000);
}

static CMTime durationUS(int64_t us)
{
    return us < 0 ? kCMTimeInvalid : timeUS(us);
}

static int64_t micros(CMTime time, int64_t fallback)
{
    if (!CMTIME_IS_NUMERIC(time))
        return fallback;
    return CMTimeConvertScale(time, 1000000, kCMTimeRoundingMethod_RoundTowardZero).value;
}

static bool dimensionsValid(uint32_t width, uint32_t height)
{
    return width && height && width <= WMAppleMaxDimension && height <= WMAppleMaxDimension;
}

typedef struct {
    const uint8_t *p;
    size_t remaining;
} Bytes;

static bool take(Bytes *bytes, size_t count, const uint8_t **out)
{
    if (count > bytes->remaining)
        return false;
    *out = bytes->p;
    bytes->p += count;
    bytes->remaining -= count;
    return true;
}

static unsigned be16(const uint8_t *p)
{
    return (unsigned)p[0] << 8 | p[1];
}

typedef struct {
    const uint8_t *nals[MaxParameterSets];
    size_t lengths[MaxParameterSets];
    size_t count;
    unsigned lengthSize;
    WMAppleVideoInfo info;
    bool sawSPS;
} ParameterSets;

static bool sameVideoInfo(const WMAppleVideoInfo *a, const WMAppleVideoInfo *b)
{
    return a->width == b->width && a->height == b->height &&
           a->bitDepth == b->bitDepth && a->rangeKnown == b->rangeKnown &&
           a->fullRange == b->fullRange && a->primaries == b->primaries &&
           a->transfer == b->transfer && a->matrix == b->matrix;
}

static bool checkSPS(WMAppleVideoCodec codec, const uint8_t *nal, size_t size, ParameterSets *sets)
{
    WMAppleVideoInfo info = {.primaries = 2, .transfer = 2, .matrix = 2};
    bool valid = codec == WMAppleH264 ? parseAVCSPS(nal, size, &info) : parseHEVCSPS(nal, size, &info);
    if (!valid)
        return false;
    if (!sets->sawSPS) {
        sets->info = info;
        sets->sawSPS = true;
        return true;
    }
    if (!sameVideoInfo(&sets->info, &info))
        return false;
    if (info.reorderDepth > sets->info.reorderDepth)
        sets->info.reorderDepth = info.reorderDepth;
    return true;
}

static bool checkNAL(WMAppleVideoCodec codec, unsigned type, const uint8_t *nal, size_t size)
{
    if (size < (codec == WMAppleH264 ? 2U : 3U) || (nal[0] & 0x80))
        return false;
    if (codec == WMAppleH264)
        return (nal[0] & 31) == type;
    return ((nal[0] >> 1) & 63) == type && (nal[0] & 1) == 0 && (nal[1] >> 3) == 0 && (nal[1] & 7) != 0;
}

static bool parseParameterArray(Bytes *bytes, WMAppleVideoCodec codec, unsigned type,
                                unsigned count, ParameterSets *sets)
{
    if (count > MaxParameterSets - sets->count)
        return false;
    for (unsigned i = 0; i < count; ++i) {
        const uint8_t *length, *nal;
        if (!take(bytes, 2, &length))
            return false;
        size_t size = be16(length);
        if (size > WMAppleMaxSPSBytes || !take(bytes, size, &nal) || !checkNAL(codec, type, nal, size))
            return false;
        bool isSPS = type == (codec == WMAppleH264 ? 7 : 33);
        if (isSPS && !checkSPS(codec, nal, size, sets))
            return false;
        sets->nals[sets->count] = nal;
        sets->lengths[sets->count++] = size;
    }
    return true;
}

static bool parseAVCC(Bytes bytes, ParameterSets *sets)
{
    const uint8_t *header, *pps;
    if (!take(&bytes, 6, &header) || header[0] != 1)
        return false;
    sets->lengthSize = (header[4] & 3) + 1;
    unsigned sps = header[5] & 31;
    if (!sps || !parseParameterArray(&bytes, WMAppleH264, 7, sps, sets) ||
        !take(&bytes, 1, &pps) || !pps[0] ||
        !parseParameterArray(&bytes, WMAppleH264, 8, pps[0], sets))
        return false;
    /* SPS validation above is authoritative. Some muxers write zero in the
     * redundant chroma field even when the stream is 4:2:0. */
    if (bytes.remaining) {
        const uint8_t *extension;
        if (!extendedAVCProfile(header[1]) || !take(&bytes, 4, &extension) ||
            (extension[0] & 3) > 1 || (extension[1] & 7) || (extension[2] & 7) ||
            !parseParameterArray(&bytes, WMAppleH264, 13, extension[3], sets))
            return false;
    }
    return sets->lengthSize != 3 && !bytes.remaining;
}

static bool parseHVCC(Bytes bytes, ParameterSets *sets)
{
    const uint8_t *header;
    if (!take(&bytes, 23, &header) || header[0] != 1)
        return false;
    sets->lengthSize = (header[21] & 3) + 1;
    bool sawVPS = false, sawPPS = false;
    for (unsigned i = 0; i < header[22]; ++i) {
        const uint8_t *array;
        if (!take(&bytes, 3, &array))
            return false;
        unsigned type = array[0] & 63;
        unsigned count = be16(array + 1);
        if (type != 32 && type != 33 && type != 34 && type != 39 && type != 40)
            return false;
        sawVPS |= type == 32 && count;
        sawPPS |= type == 34 && count;
        if (!parseParameterArray(&bytes, WMAppleHEVC, type, count, sets))
            return false;
    }
    return sawVPS && sawPPS && sets->sawSPS && sets->lengthSize != 3 && !bytes.remaining;
}

static bool accessUnitValid(const WMAppleVideoInput *input, WMAppleVideoCodec codec,
                            unsigned lengthSize, const WMAppleVideoInfo *info)
{
    Bytes bytes = {input->data, input->size};
    bool key = false, sawSlice = false;
    for (unsigned i = 0; bytes.remaining; ++i) {
        const uint8_t *length, *nal;
        if (i >= 4096 || !take(&bytes, lengthSize, &length))
            return false;
        size_t size = 0;
        for (unsigned j = 0; j < lengthSize; ++j)
            size = size << 8 | length[j];
        if (!size || !take(&bytes, size, &nal))
            return false;
        unsigned type = codec == WMAppleH264 ? nal[0] & 31 : (nal[0] >> 1) & 63;
        if (!checkNAL(codec, type, nal, size))
            return false;
        bool isSPS = type == (codec == WMAppleH264 ? 7 : 33);
        if (isSPS) {
            ParameterSets sets = {0};
            if (!checkSPS(codec, nal, size, &sets) || !sameVideoInfo(info, &sets.info) ||
                sets.info.reorderDepth > info->reorderDepth)
                return false;
        }
        if (codec == WMAppleH264) {
            sawSlice |= type >= 1 && type <= 5;
            key |= type == 5;
        } else {
            sawSlice |= type < 32;
            key |= type >= 16 && type <= 21;
        }
    }
    return sawSlice && (!input->key || key);
}

struct WMAppleVideoDecoder {
    VTDecompressionSessionRef session;
    CMVideoFormatDescriptionRef format;
    WMAppleVideoCodec codec;
    WMAppleHardware hardware;
    WMAppleVideoInfo info;
    unsigned nalLengthSize;
    bool needsKey, hasReadyTimestamp;
    int64_t lastReadyTimestamp;
    WMAppleVideoOutput frames[MaxDecodedFrames];
    size_t frameCount, readyCount, frameLimit;
};

typedef struct {
    CVPixelBufferRef pixel;
    OSStatus status;
    VTDecodeInfoFlags flags;
} Decoded;

static void videoDecoded(void *context, void *frame, OSStatus status, VTDecodeInfoFlags flags,
                         CVImageBufferRef image, CMTime pts, CMTime duration)
{
    (void)context;
    (void)pts;
    (void)duration;
    Decoded *decoded = frame;
    decoded->status = status;
    decoded->flags = flags;
    if (!status && !(flags & kVTDecodeInfo_FrameDropped) && image && !decoded->pixel)
        decoded->pixel = CVPixelBufferRetain(image);
}

static void closeDecoderSession(WMAppleVideoDecoder *decoder)
{
    if (decoder->session) {
        VTDecompressionSessionInvalidate(decoder->session);
        CFRelease(decoder->session);
        decoder->session = NULL;
    }
}

static OSStatus openDecoderSession(WMAppleVideoDecoder *decoder)
{
    @autoreleasepool {
        NSMutableDictionary *specification = [@{
            (__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder:
                @(decoder->hardware != WMApplePreferSoftware),
        } mutableCopy];
        if (decoder->hardware == WMAppleRequireHardware)
            specification[(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder] = @YES;

        OSType pixelFormat;
        if (decoder->info.bitDepth == 10)
            pixelFormat = decoder->info.fullRange ? kCVPixelFormatType_420YpCbCr10BiPlanarFullRange : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange;
        else
            pixelFormat = decoder->info.fullRange ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
        NSDictionary *attributes = @{
            (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{},
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(pixelFormat),
        };
        VTDecompressionOutputCallbackRecord callback = {videoDecoded, NULL};
        OSStatus status = VTDecompressionSessionCreate(NULL, decoder->format,
            (__bridge CFDictionaryRef)specification, (__bridge CFDictionaryRef)attributes, &callback, &decoder->session);
        if (status)
            return status;
        CFBooleanRef hardware = NULL;
        status = VTSessionCopyProperty(decoder->session, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
                                       NULL, &hardware);
        if (!status && hardware) {
            decoder->info.hardware = CFBooleanGetValue(hardware);
            CFRelease(hardware);
        }
        return noErr;
    }
}

WMAppleResult wmAppleVideoDecoderCreate(const WMAppleVideoDecoderConfig *config,
                                        WMAppleVideoInfo *info, WMAppleVideoDecoder **output)
{
    if (!output || !info || !config)
        return result(WMAppleInvalid, 0);
    *output = NULL;
    if (!dimensionsValid(config->width, config->height) || config->hardware > WMAppleRequireHardware ||
        config->descriptionSize > MaxDescription)
        return result(WMAppleInvalid, 0);
    if (config->codec != WMAppleH264 && config->codec != WMAppleHEVC)
        return result(WMAppleUnsupported, 0);
    if (!config->description || !config->descriptionSize)
        return result(WMAppleUnsupported, 0);

    ParameterSets sets = {0};
    Bytes bytes = {config->description, config->descriptionSize};
    bool parsed = config->codec == WMAppleH264 ? parseAVCC(bytes, &sets) : parseHVCC(bytes, &sets);
    if (!parsed || sets.info.width > config->width || sets.info.height > config->height)
        return result(WMAppleInvalid, 0);
    /* Include room for the next output and alignment padding. */
    size_t rowBytes = ((size_t)sets.info.width * (sets.info.bitDepth == 10 ? 2 : 1) + 255) & ~(size_t)255;
    size_t rows = ((size_t)sets.info.height + 31) & ~(size_t)31;
    size_t frameLimit = MaxDecodedBytes / (rowBytes * rows * 3 / 2);
    if (frameLimit < sets.info.reorderDepth + 2)
        return result(WMAppleLimit, 0);

    WMAppleVideoDecoder *decoder = calloc(1, sizeof(*decoder));
    if (!decoder)
        return result(WMAppleLimit, 0);
    decoder->info = sets.info;
    decoder->codec = config->codec;
    decoder->hardware = config->hardware;
    decoder->nalLengthSize = sets.lengthSize;
    decoder->frameLimit = MIN(frameLimit, MaxDecodedFrames);
    decoder->needsKey = true;

    OSStatus status;
    if (decoder->codec == WMAppleH264)
        status = CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, sets.count, sets.nals,
            sets.lengths, sets.lengthSize, &decoder->format);
    else
        status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(NULL, sets.count, sets.nals,
            sets.lengths, sets.lengthSize, NULL, &decoder->format);
    if (!status)
        status = openDecoderSession(decoder);
    if (status) {
        wmAppleVideoDecoderDestroy(decoder);
        return configureResult(status);
    }
    *info = decoder->info;
    *output = decoder;
    return result(WMAppleOK, 0);
}

static OSStatus createSample(CMVideoFormatDescriptionRef format, const WMAppleVideoInput *input,
                             CMSampleBufferRef *sample)
{
    CMBlockBufferRef block = NULL;
    OSStatus status = CMBlockBufferCreateWithMemoryBlock(NULL, NULL, input->size, NULL, NULL, 0,
        input->size, kCMBlockBufferAssureMemoryNowFlag, &block);
    if (!status)
        status = CMBlockBufferReplaceDataBytes(input->data, block, 0, input->size);
    if (!status) {
        CMSampleTimingInfo timing = {durationUS(input->duration), timeUS(input->timestamp), kCMTimeInvalid};
        status = CMSampleBufferCreateReady(NULL, block, format, 1, 1, &timing, 1, &input->size, sample);
    }
    if (block)
        CFRelease(block);
    if (!status && !input->key) {
        CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(*sample, true);
        if (attachments)
            CFDictionarySetValue((CFMutableDictionaryRef)CFArrayGetValueAtIndex(attachments, 0),
                                 kCMSampleAttachmentKey_NotSync, kCFBooleanTrue);
    }
    return status;
}

static bool storeFrame(WMAppleVideoDecoder *decoder, WMAppleVideoOutput frame)
{
    if (decoder->hasReadyTimestamp && frame.timestamp < decoder->lastReadyTimestamp)
        return false;
    size_t index = decoder->frameCount++;
    while (index > decoder->readyCount && frame.timestamp < decoder->frames[index - 1].timestamp) {
        decoder->frames[index] = decoder->frames[index - 1];
        --index;
    }
    decoder->frames[index] = frame;
    if (decoder->frameCount - decoder->readyCount > decoder->info.reorderDepth) {
        decoder->hasReadyTimestamp = true;
        decoder->lastReadyTimestamp = decoder->frames[decoder->readyCount++].timestamp;
    }
    return true;
}

WMAppleResult wmAppleVideoDecoderDecode(WMAppleVideoDecoder *decoder, const WMAppleVideoInput *input)
{
    if (!decoder || !input || !input->data || !input->size)
        return result(WMAppleInvalid, 0);
    if (input->size > MaxAccessUnit)
        return result(WMAppleLimit, 0);
    if (decoder->needsKey && !input->key)
        return result(WMAppleKeyRequired, 0);
    if (!input->decodeOnly && decoder->frameCount == decoder->frameLimit)
        return result(WMAppleWouldBlock, 0);
    if (!accessUnitValid(input, decoder->codec, decoder->nalLengthSize, &decoder->info)) {
        decoder->needsKey = true;
        return result(WMAppleDropped, 0);
    }
    if (!decoder->session) {
        OSStatus status = openDecoderSession(decoder);
        if (status)
            return configureResult(status);
    }

    CMSampleBufferRef sample = NULL;
    OSStatus status = createSample(decoder->format, input, &sample);
    if (status)
        return runtimeResult(status);
    VTDecodeFrameFlags flags = input->decodeOnly ? kVTDecodeFrame_DoNotOutputFrame : 0;
    Decoded decoded = {0};
    /* With asynchronous and temporal processing disabled, the callback has
     * completed before DecodeFrame returns, including after a helper loss. */
    status = VTDecompressionSessionDecodeFrame(decoder->session, sample, flags, &decoded, NULL);
    CFRelease(sample);
    if (!status)
        status = decoded.status;
    WMAppleResult outcome = runtimeResult(status);
    if (outcome.status == WMAppleLost ||
        (outcome.status == WMAppleDropped && decoder->codec == WMAppleH264 && !decoder->info.hardware))
        closeDecoderSession(decoder);
    decoder->needsKey = outcome.status != WMAppleOK;
    if (decoded.flags & kVTDecodeInfo_FrameDropped) {
        decoder->needsKey = true;
        if (outcome.status == WMAppleOK)
            outcome = result(WMAppleDropped, 0);
    }
    if (!decoded.pixel)
        return outcome;
    if (outcome.status != WMAppleOK || input->decodeOnly) {
        CVPixelBufferRelease(decoded.pixel);
        return outcome;
    }
    if (CVPixelBufferGetWidth(decoded.pixel) > decoder->info.width ||
        CVPixelBufferGetHeight(decoded.pixel) > decoder->info.height) {
        CVPixelBufferRelease(decoded.pixel);
        decoder->needsKey = true;
        return result(WMAppleDropped, 0);
    }
    if (!storeFrame(decoder, (WMAppleVideoOutput){decoded.pixel, input->timestamp, input->duration, input->cookie})) {
        CVPixelBufferRelease(decoded.pixel);
        decoder->needsKey = true;
        return result(WMAppleDropped, 0);
    }
    return outcome;
}

WMAppleResult wmAppleVideoDecoderDrain(WMAppleVideoDecoder *decoder)
{
    if (!decoder)
        return result(WMAppleInvalid, 0);
    decoder->needsKey = true;
    decoder->readyCount = decoder->frameCount;
    if (decoder->readyCount) {
        decoder->hasReadyTimestamp = true;
        decoder->lastReadyTimestamp = decoder->frames[decoder->readyCount - 1].timestamp;
    }
    return result(WMAppleOK, 0);
}

WMAppleResult wmAppleVideoDecoderReset(WMAppleVideoDecoder *decoder)
{
    if (!decoder)
        return result(WMAppleInvalid, 0);
    closeDecoderSession(decoder);
    decoder->needsKey = true;
    for (size_t i = 0; i < decoder->frameCount; ++i)
        CVPixelBufferRelease(decoder->frames[i].buffer);
    decoder->frameCount = decoder->readyCount = 0;
    decoder->hasReadyTimestamp = false;
    return result(WMAppleOK, 0);
}

bool wmAppleVideoDecoderPop(WMAppleVideoDecoder *decoder, WMAppleVideoOutput *output)
{
    if (!decoder || !output || !decoder->readyCount)
        return false;
    *output = decoder->frames[0];
    --decoder->frameCount;
    --decoder->readyCount;
    memmove(decoder->frames, decoder->frames + 1, decoder->frameCount * sizeof(*output));
    return true;
}

void wmAppleVideoDecoderDestroy(WMAppleVideoDecoder *decoder)
{
    if (!decoder)
        return;
    wmAppleVideoDecoderReset(decoder);
    if (decoder->format)
        CFRelease(decoder->format);
    free(decoder);
}

IOSurfaceRef wmAppleRetainSurface(CVPixelBufferRef buffer)
{
    IOSurfaceRef surface = buffer ? CVPixelBufferGetIOSurface(buffer) : NULL;
    if (surface) {
        CFRetain(surface);
        IOSurfaceIncrementUseCount(surface);
    }
    return surface;
}

void wmAppleReleaseSurface(IOSurfaceRef surface)
{
    if (surface) {
        IOSurfaceDecrementUseCount(surface);
        CFRelease(surface);
    }
}

// The Metal textures can outlive the media handle and be retained by in-flight
// render commands. Keep the IOSurface out of the decoder's pool until both
// texture objects have been released by Metal.
@interface WMAppleMetalFrameLease : NSObject {
@public
    IOSurfaceRef _surface;
    const void *_context;
    void (*_releaseContext)(const void *);
}
@end

@implementation WMAppleMetalFrameLease
- (void)dealloc
{
    wmAppleReleaseSurface(_surface);
    if (_releaseContext)
        _releaseContext(_context);
}
@end

bool wmAppleCreateMetalPlanes(CVPixelBufferRef buffer, void *metalDevice,
    const void *context, void (*releaseContext)(const void *), WMAppleMetalPlane output[2])
{
    @autoreleasepool {
        id<MTLDevice> device = (__bridge id<MTLDevice>)metalDevice;
        if (!device.hasUnifiedMemory)
            return false;
        OSType format = CVPixelBufferGetPixelFormatType(buffer);
        if ((format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange &&
             format != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) ||
            CVPixelBufferGetPlaneCount(buffer) != 2)
            return false;

        WMAppleMetalFrameLease *lease = [WMAppleMetalFrameLease new];
        if (!lease || !(lease->_surface = wmAppleRetainSurface(buffer)))
            return false;

        id<MTLTexture> textures[2];
        const MTLPixelFormat formats[] = { MTLPixelFormatR8Unorm, MTLPixelFormatRG8Unorm };
        for (size_t plane = 0; plane < 2; ++plane) {
            size_t width = CVPixelBufferGetWidthOfPlane(buffer, plane);
            size_t height = CVPixelBufferGetHeightOfPlane(buffer, plane);
            if (!width || !height || width > UINT32_MAX || height > UINT32_MAX)
                return false;
            MTLTextureDescriptor *descriptor = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:formats[plane]
                width:width height:height mipmapped:NO];
            descriptor.usage = MTLTextureUsageShaderRead;
            descriptor.storageMode = MTLStorageModeShared;
            textures[plane] = [device newTextureWithDescriptor:descriptor iosurface:lease->_surface plane:plane];
            if (!textures[plane])
                return false;
            output[plane].width = (uint32_t)width;
            output[plane].height = (uint32_t)height;
        }

        static char leaseKey;
        lease->_context = context;
        lease->_releaseContext = releaseContext;
        for (size_t plane = 0; plane < 2; ++plane) {
            objc_setAssociatedObject(textures[plane], &leaseKey, lease, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            output[plane].texture = (__bridge_retained void *)textures[plane];
        }
        return true;
    }
}

typedef struct {
    uintptr_t ticket;
    uint64_t cookie;
    int64_t timestamp, duration;
} PendingEncode;

typedef struct {
    PendingEncode input;
    CMSampleBufferRef sample;
    size_t size;
    WMAppleResult result;
} Encoded;

struct WMAppleVideoEncoder {
    VTCompressionSessionRef session;
    WMAppleVideoEncoderConfig config;
    pthread_mutex_t lock;
    PendingEncode pending[MaxEncodedFrames];
    uintptr_t nextTicket;
    Encoded output[MaxEncodedFrames];
    size_t pendingCount, outputHead, outputCount, outputBytes;
    int64_t lastTimestamp;
    bool hasTimestamp, forceKey;
};

static void finishEncode(WMAppleVideoEncoder *encoder, uintptr_t ticket, OSStatus status,
                         VTEncodeInfoFlags flags, CMSampleBufferRef sample)
{
    pthread_mutex_lock(&encoder->lock);
    size_t index = 0;
    while (index < MaxEncodedFrames && encoder->pending[index].ticket != ticket)
        ++index;
    if (!ticket || index == MaxEncodedFrames) {
        pthread_mutex_unlock(&encoder->lock);
        return;
    }
    PendingEncode input = encoder->pending[index];
    encoder->pending[index].ticket = 0;
    --encoder->pendingCount;
    WMAppleResult outcome = runtimeResult(status);
    if (!status && (!sample || flags & kVTEncodeInfo_FrameDropped))
        outcome = result(WMAppleDropped, 0);
    size_t size = 0;
    if (outcome.status == WMAppleOK) {
        size = CMSampleBufferGetTotalSampleSize(sample);
        if (!size || size > MaxAccessUnit || size > MaxEncodedBytes - encoder->outputBytes)
            outcome = result(WMAppleLimit, 0);
    }
    if (outcome.status == WMAppleOK) {
        CFRetain(sample);
        encoder->outputBytes += size;
    } else {
        sample = NULL;
        size = 0;
    }
    size_t tail = (encoder->outputHead + encoder->outputCount) % MaxEncodedFrames;
    encoder->output[tail] = (Encoded){input, sample, size, outcome};
    ++encoder->outputCount;
    pthread_mutex_unlock(&encoder->lock);
}

static void videoEncoded(void *context, void *frame, OSStatus status, VTEncodeInfoFlags flags,
                         CMSampleBufferRef sample)
{
    finishEncode(context, (uintptr_t)frame, status, flags, sample);
}

static OSStatus setUInt(VTSessionRef session, CFStringRef key, uint32_t value)
{
    int64_t wide = value;
    CFNumberRef number = CFNumberCreate(NULL, kCFNumberSInt64Type, &wide);
    if (!number)
        return kVTAllocationFailedErr;
    OSStatus status = VTSessionSetProperty(session, key, number);
    CFRelease(number);
    return status;
}

static OSStatus setFramerate(VTSessionRef session, uint32_t framerateMilli)
{
    double value = framerateMilli / 1000.0;
    CFNumberRef number = CFNumberCreate(NULL, kCFNumberDoubleType, &value);
    if (!number)
        return kVTAllocationFailedErr;
    OSStatus status = VTSessionSetProperty(session, kVTCompressionPropertyKey_ExpectedFrameRate, number);
    CFRelease(number);
    return status;
}

static void closeEncoderSession(WMAppleVideoEncoder *encoder)
{
    if (encoder->session) {
        VTCompressionSessionInvalidate(encoder->session);
        CFRelease(encoder->session);
        encoder->session = NULL;
    }
}

static OSStatus openEncoderSession(WMAppleVideoEncoder *encoder)
{
    const WMAppleVideoEncoderConfig *config = &encoder->config;
    @autoreleasepool {
        NSMutableDictionary *specification = [@{
            (__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder:
                @(config->hardware != WMApplePreferSoftware),
        } mutableCopy];
        if (config->hardware == WMAppleRequireHardware)
            specification[(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder] = @YES;
        OSStatus status = VTCompressionSessionCreate(NULL, config->width, config->height, config->codec,
            (__bridge CFDictionaryRef)specification, NULL, NULL, videoEncoded, encoder, &encoder->session);
        if (status)
            return status;
        CFStringRef profile = kVTProfileLevel_H264_High_AutoLevel;
        if (config->codec == WMAppleHEVC)
            profile = config->tenBit ? kVTProfileLevel_HEVC_Main10_AutoLevel : kVTProfileLevel_HEVC_Main_AutoLevel;
        status = VTSessionSetProperty(encoder->session, kVTCompressionPropertyKey_ProfileLevel, profile);
        if (!status)
            status = VTSessionSetProperty(encoder->session, kVTCompressionPropertyKey_RealTime,
                                           config->realtime ? kCFBooleanTrue : kCFBooleanFalse);
        if (!status)
            status = VTSessionSetProperty(encoder->session, kVTCompressionPropertyKey_AllowFrameReordering,
                                           config->allowReordering ? kCFBooleanTrue : kCFBooleanFalse);
        if (!status)
            status = setFramerate(encoder->session, config->framerateMilli);
        if (!status)
            status = setUInt(encoder->session, kVTCompressionPropertyKey_AverageBitRate, config->bitrate);
        if (!status)
            status = VTCompressionSessionPrepareToEncodeFrames(encoder->session);
        if (status)
            closeEncoderSession(encoder);
        return status;
    }
}

WMAppleResult wmAppleVideoEncoderCreate(const WMAppleVideoEncoderConfig *config, WMAppleVideoEncoder **output)
{
    if (!config || !output)
        return result(WMAppleInvalid, 0);
    *output = NULL;
    if (!dimensionsValid(config->width, config->height) || !config->bitrate || !config->framerateMilli ||
        config->hardware > WMAppleRequireHardware)
        return result(WMAppleInvalid, 0);
    if ((config->codec != WMAppleH264 && config->codec != WMAppleHEVC) ||
        (config->tenBit && config->codec == WMAppleH264))
        return result(WMAppleUnsupported, 0);
    WMAppleVideoEncoder *encoder = calloc(1, sizeof(*encoder));
    if (!encoder)
        return result(WMAppleLimit, 0);
    if (pthread_mutex_init(&encoder->lock, NULL)) {
        free(encoder);
        return result(WMAppleLimit, 0);
    }
    encoder->config = *config;
    encoder->forceKey = true;
    OSStatus status = openEncoderSession(encoder);
    if (status) {
        wmAppleVideoEncoderDestroy(encoder);
        return configureResult(status);
    }
    *output = encoder;
    return result(WMAppleOK, 0);
}

WMAppleResult wmAppleVideoEncoderEncode(WMAppleVideoEncoder *encoder, const WMAppleEncodeInput *input)
{
    if (!encoder || !input || !input->buffer)
        return result(WMAppleInvalid, 0);
    if (CVPixelBufferGetWidth(input->buffer) != encoder->config.width ||
        CVPixelBufferGetHeight(input->buffer) != encoder->config.height ||
        (encoder->hasTimestamp && input->timestamp <= encoder->lastTimestamp))
        return result(WMAppleInvalid, 0);
    if (!encoder->session) {
        OSStatus status = openEncoderSession(encoder);
        if (status)
            return configureResult(status);
    }

    pthread_mutex_lock(&encoder->lock);
    if (encoder->nextTicket == UINTPTR_MAX) {
        pthread_mutex_unlock(&encoder->lock);
        return result(WMAppleLimit, 0);
    }
    if (encoder->pendingCount + encoder->outputCount == MaxEncodedFrames ||
        encoder->outputBytes > MaxEncodedBytes - MaxAccessUnit) {
        pthread_mutex_unlock(&encoder->lock);
        return result(WMAppleWouldBlock, 0);
    }
    size_t index = 0;
    while (encoder->pending[index].ticket)
        ++index;
    uintptr_t ticket = ++encoder->nextTicket;
    encoder->pending[index] = (PendingEncode){ticket, input->cookie, input->timestamp, input->duration};
    ++encoder->pendingCount;
    pthread_mutex_unlock(&encoder->lock);

    VTEncodeInfoFlags flags = 0;
    @autoreleasepool {
        NSDictionary *options = input->key || encoder->forceKey ?
            @{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame: @YES} : nil;
        OSStatus status = VTCompressionSessionEncodeFrame(encoder->session, input->buffer, timeUS(input->timestamp),
            durationUS(input->duration), (__bridge CFDictionaryRef)options, (void *)ticket, &flags);
        if (status) {
            pthread_mutex_lock(&encoder->lock);
            if (encoder->pending[index].ticket == ticket) {
                encoder->pending[index].ticket = 0;
                --encoder->pendingCount;
            }
            pthread_mutex_unlock(&encoder->lock);
            return runtimeResult(status);
        }
    }
    if (flags & kVTEncodeInfo_FrameDropped)
        finishEncode(encoder, ticket, noErr, flags, NULL);
    encoder->lastTimestamp = input->timestamp;
    encoder->hasTimestamp = true;
    encoder->forceKey = false;
    return result(WMAppleOK, 0);
}

WMAppleResult wmAppleVideoEncoderSetRates(WMAppleVideoEncoder *encoder, uint32_t bitrate, uint32_t framerateMilli)
{
    if (!encoder || !bitrate || !framerateMilli)
        return result(WMAppleInvalid, 0);
    if (encoder->session) {
        OSStatus status = setFramerate(encoder->session, framerateMilli);
        if (status)
            return configureResult(status);
        status = setUInt(encoder->session, kVTCompressionPropertyKey_AverageBitRate, bitrate);
        if (status) {
            setFramerate(encoder->session, encoder->config.framerateMilli);
            return configureResult(status);
        }
    }
    encoder->config.bitrate = bitrate;
    encoder->config.framerateMilli = framerateMilli;
    return result(WMAppleOK, 0);
}

WMAppleResult wmAppleVideoEncoderDrain(WMAppleVideoEncoder *encoder)
{
    if (!encoder)
        return result(WMAppleInvalid, 0);
    if (!encoder->session)
        return result(WMAppleOK, 0);
    OSStatus status = VTCompressionSessionCompleteFrames(encoder->session, kCMTimeInvalid);
    return runtimeResult(status);
}

WMAppleResult wmAppleVideoEncoderReset(WMAppleVideoEncoder *encoder)
{
    if (!encoder)
        return result(WMAppleInvalid, 0);
    closeEncoderSession(encoder);
    for (size_t i = 0; i < encoder->outputCount; ++i) {
        CMSampleBufferRef sample = encoder->output[(encoder->outputHead + i) % MaxEncodedFrames].sample;
        if (sample)
            CFRelease(sample);
    }
    memset(encoder->pending, 0, sizeof(encoder->pending));
    encoder->pendingCount = encoder->outputHead = encoder->outputCount = encoder->outputBytes = 0;
    encoder->hasTimestamp = false;
    encoder->forceKey = true;
    return result(WMAppleOK, 0);
}

static CFDataRef copyDecoderConfig(CMSampleBufferRef sample, WMAppleVideoCodec codec)
{
    CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
    if (!format)
        return NULL;
    CFDictionaryRef extensions = CMFormatDescriptionGetExtension(format, kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms);
    if (!extensions || CFGetTypeID(extensions) != CFDictionaryGetTypeID())
        return NULL;
    CFDataRef data = CFDictionaryGetValue(extensions, codec == WMAppleH264 ? CFSTR("avcC") : CFSTR("hvcC"));
    if (!data || CFGetTypeID(data) != CFDataGetTypeID() || CFDataGetLength(data) > MaxDescription)
        return NULL;
    return CFRetain(data);
}

bool wmAppleVideoEncoderPop(WMAppleVideoEncoder *encoder, WMAppleEncodedVideo *output)
{
    if (!encoder || !output)
        return false;
    pthread_mutex_lock(&encoder->lock);
    if (!encoder->outputCount) {
        pthread_mutex_unlock(&encoder->lock);
        return false;
    }
    Encoded encoded = encoder->output[encoder->outputHead];
    encoder->outputHead = (encoder->outputHead + 1) % MaxEncodedFrames;
    --encoder->outputCount;
    encoder->outputBytes -= encoded.size;
    pthread_mutex_unlock(&encoder->lock);

    *output = (WMAppleEncodedVideo){
        .result = encoded.result,
        .timestamp = encoded.input.timestamp,
        .duration = encoded.input.duration,
        .decodeTimestamp = INT64_MIN,
        .cookie = encoded.input.cookie,
    };
    if (!encoded.sample)
        return true;
    output->decodeTimestamp = micros(CMSampleBufferGetDecodeTimeStamp(encoded.sample), INT64_MIN);
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(encoded.sample, false);
    output->key = !attachments || !CFDictionaryContainsKey(CFArrayGetValueAtIndex(attachments, 0), kCMSampleAttachmentKey_NotSync);
    output->description = copyDecoderConfig(encoded.sample, encoder->config.codec);

    CFMutableDataRef bytes = CFDataCreateMutable(NULL, encoded.size);
    if (bytes) {
        CFDataSetLength(bytes, encoded.size);
        OSStatus status = CMBlockBufferCopyDataBytes(CMSampleBufferGetDataBuffer(encoded.sample),
            0, encoded.size, CFDataGetMutableBytePtr(bytes));
        if (!status)
            output->data = bytes;
        else {
            CFRelease(bytes);
            output->result = runtimeResult(status);
        }
    } else {
        output->result = result(WMAppleLimit, 0);
    }
    CFRelease(encoded.sample);
    return true;
}

void wmAppleVideoEncoderDestroy(WMAppleVideoEncoder *encoder)
{
    if (!encoder)
        return;
    wmAppleVideoEncoderReset(encoder);
    pthread_mutex_destroy(&encoder->lock);
    free(encoder);
}

size_t wmAppleVideoDecoderBufferedFrames(const WMAppleVideoDecoder *decoder)
{
    return decoder ? decoder->frameCount : 0;
}

WMAppleResult wmAppleVideoFrameCopy(CVPixelBufferRef buffer, uint8_t *destination, size_t capacity,
    size_t *size, uint32_t strides[2], uint32_t *chromaOffset)
{
    if (!buffer || !size || !strides || !chromaOffset)
        return result(WMAppleInvalid, 0);
    OSType format = CVPixelBufferGetPixelFormatType(buffer);
    bool tenBit = format == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange ||
                  format == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange;
    if ((!tenBit && format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange &&
        format != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) || CVPixelBufferGetPlaneCount(buffer) != 2)
        return result(WMAppleUnsupported, 0);
    size_t width = CVPixelBufferGetWidth(buffer), height = CVPixelBufferGetHeight(buffer);
    if (!width || !height || width > WMAppleMaxDimension || height > WMAppleMaxDimension)
        return result(WMAppleLimit, 0);
    strides[0] = (uint32_t)width * (tenBit ? 2 : 1);
    strides[1] = (uint32_t)((width + 1) / 2) * (tenBit ? 4 : 2);
    *chromaOffset = strides[0] * (uint32_t)height;
    *size = *chromaOffset + strides[1] * ((height + 1) / 2);
    if (!destination)
        return result(WMAppleOK, 0);
    if (capacity < *size)
        return result(WMAppleWouldBlock, 0);

    CVReturn lock = CVPixelBufferLockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
    if (lock)
        return result(WMAppleError, lock);
    WMAppleResult outcome = result(WMAppleOK, 0);
    for (size_t plane = 0; plane < 2; ++plane) {
        size_t rows = plane ? (height + 1) / 2 : height;
        const uint8_t *source = CVPixelBufferGetBaseAddressOfPlane(buffer, plane);
        size_t stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
        if (!source || stride < strides[plane] || CVPixelBufferGetHeightOfPlane(buffer, plane) < rows) {
            outcome = result(WMAppleError, 0);
            break;
        }
        uint8_t *output = destination + (plane ? *chromaOffset : 0);
        for (size_t row = 0; row < rows; ++row)
            memcpy(output + row * strides[plane], source + row * stride, strides[plane]);
    }
    CVPixelBufferUnlockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
    return outcome;
}
