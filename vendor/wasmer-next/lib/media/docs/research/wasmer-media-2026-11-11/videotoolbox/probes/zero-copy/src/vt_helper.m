// C entry points over VideoToolbox / CoreVideo for the zero-copy spike.
//
// Everything that touches Metal textures or wgpu lives on the Rust side; this
// file only produces IOSurface-backed CVPixelBuffers with known content
// (filled by hand, or encoded and decoded again by VideoToolbox), reads them
// back on the CPU, and wraps the two Objective-C-only pieces the Rust side
// needs: CVMetalTextureCache and a dealloc hook on an arbitrary object.
//
// Built with -fobjc-arc by build.rs.

#import <CoreFoundation/CoreFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <VideoToolbox/VideoToolbox.h>
#import <objc/runtime.h>

#define ZC_BLOCK 64

// ---------------------------------------------------------------------------
// The pattern: a grid of 64x64 luma blocks, each a flat (Y, Cb, Cr) that
// depends on the block position and a seed. Values are video range.
// `bits` is 8 or 10; the result is in code values of that depth.
// ---------------------------------------------------------------------------
void zc_pattern(int bits, int seed, int x, int y, uint16_t out[3]) {
    int bx = x / ZC_BLOCK, by = y / ZC_BLOCK;
    int luma = 16 + ((bx * 37 + by * 91 + seed * 53) % 220);         // 16..235
    int cb = 16 + ((bx * 59 + by * 23 + seed * 101 + 7) % 225);      // 16..240
    int cr = 16 + ((bx * 83 + by * 47 + seed * 29 + 3) % 225);       // 16..240
    if (bits == 10) {
        // Use the two extra bits, so a path that drops them is caught.
        luma = luma * 4 + ((bx + seed) & 3);
        cb = cb * 4 + ((by + seed) & 3);
        cr = cr * 4 + ((bx + by) & 3);
    }
    out[0] = (uint16_t)luma;
    out[1] = (uint16_t)cb;
    out[2] = (uint16_t)cr;
}

static int bits_of(OSType fourcc) {
    switch (fourcc) {
    case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange:
    case kCVPixelFormatType_420YpCbCr8BiPlanarFullRange:
        return 8;
    case kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange:
    case kCVPixelFormatType_420YpCbCr10BiPlanarFullRange:
        return 10;
    default:
        return 0;
    }
}

// Overwrites both planes with pattern(seed). Returns 0 on success.
int zc_fill(CVPixelBufferRef pb, int seed) {
    int bits = bits_of(CVPixelBufferGetPixelFormatType(pb));
    if (!bits || CVPixelBufferGetPlaneCount(pb) != 2) return -1;
    if (CVPixelBufferLockBaseAddress(pb, 0) != kCVReturnSuccess) return -2;
    size_t w = CVPixelBufferGetWidthOfPlane(pb, 0), h = CVPixelBufferGetHeightOfPlane(pb, 0);
    size_t cw = CVPixelBufferGetWidthOfPlane(pb, 1), ch = CVPixelBufferGetHeightOfPlane(pb, 1);
    uint8_t *p0 = CVPixelBufferGetBaseAddressOfPlane(pb, 0);
    uint8_t *p1 = CVPixelBufferGetBaseAddressOfPlane(pb, 1);
    size_t s0 = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
    size_t s1 = CVPixelBufferGetBytesPerRowOfPlane(pb, 1);
    uint16_t v[3];
    for (size_t y = 0; y < h; y++) {
        for (size_t x = 0; x < w; x++) {
            zc_pattern(bits, seed, (int)x, (int)y, v);
            if (bits == 8) p0[y * s0 + x] = (uint8_t)v[0];
            else ((uint16_t *)(p0 + y * s0))[x] = (uint16_t)(v[0] << 6);
        }
    }
    for (size_t y = 0; y < ch; y++) {
        for (size_t x = 0; x < cw; x++) {
            zc_pattern(bits, seed, (int)x * 2, (int)y * 2, v);
            if (bits == 8) {
                p1[y * s1 + 2 * x] = (uint8_t)v[1];
                p1[y * s1 + 2 * x + 1] = (uint8_t)v[2];
            } else {
                uint16_t *row = (uint16_t *)(p1 + y * s1);
                row[2 * x] = (uint16_t)(v[1] << 6);
                row[2 * x + 1] = (uint16_t)(v[2] << 6);
            }
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, 0);
    return 0;
}

// A new IOSurface-backed biplanar buffer filled with pattern(seed).
// `metal_key` adds kCVPixelBufferMetalCompatibilityKey.
CVPixelBufferRef zc_make_filled(int w, int h, uint32_t fourcc, int seed, int metal_key) {
    NSMutableDictionary *attrs = [@{(id)kCVPixelBufferIOSurfacePropertiesKey : @{}} mutableCopy];
    if (metal_key) attrs[(id)kCVPixelBufferMetalCompatibilityKey] = @YES;
    CVPixelBufferRef pb = NULL;
    if (CVPixelBufferCreate(NULL, w, h, fourcc, (__bridge CFDictionaryRef)attrs, &pb) != kCVReturnSuccess)
        return NULL;
    if (zc_fill(pb, seed) != 0) {
        CFRelease(pb);
        return NULL;
    }
    return pb;
}

// CPU read of the stored samples that cover luma pixel (x, y): out = Y, Cb, Cr
// as stored (8-bit values, or 16-bit words for the 10-bit formats).
int zc_read_pixel(CVPixelBufferRef pb, int x, int y, uint16_t out[3]) {
    int bits = bits_of(CVPixelBufferGetPixelFormatType(pb));
    if (!bits) return -1;
    if (CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return -2;
    const uint8_t *p0 = CVPixelBufferGetBaseAddressOfPlane(pb, 0);
    const uint8_t *p1 = CVPixelBufferGetBaseAddressOfPlane(pb, 1);
    size_t s0 = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
    size_t s1 = CVPixelBufferGetBytesPerRowOfPlane(pb, 1);
    if (bits == 8) {
        out[0] = p0[(size_t)y * s0 + x];
        out[1] = p1[(size_t)(y / 2) * s1 + 2 * (x / 2)];
        out[2] = p1[(size_t)(y / 2) * s1 + 2 * (x / 2) + 1];
    } else {
        out[0] = ((const uint16_t *)(p0 + (size_t)y * s0))[x];
        out[1] = ((const uint16_t *)(p1 + (size_t)(y / 2) * s1))[2 * (x / 2)];
        out[2] = ((const uint16_t *)(p1 + (size_t)(y / 2) * s1))[2 * (x / 2) + 1];
    }
    CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
    return 0;
}

// Copies one plane, tightly packed (no row padding), into `dst`.
// Returns the number of bytes written, or a negative error.
long zc_copy_plane(CVPixelBufferRef pb, int plane, uint8_t *dst, size_t cap) {
    int bits = bits_of(CVPixelBufferGetPixelFormatType(pb));
    if (!bits) return -1;
    if (CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return -2;
    size_t w = CVPixelBufferGetWidthOfPlane(pb, plane), h = CVPixelBufferGetHeightOfPlane(pb, plane);
    size_t bpp = (bits == 8 ? 1 : 2) * (plane == 0 ? 1 : 2);
    size_t row = w * bpp, stride = CVPixelBufferGetBytesPerRowOfPlane(pb, plane);
    long written = -3;
    if (row * h <= cap) {
        const uint8_t *src = CVPixelBufferGetBaseAddressOfPlane(pb, plane);
        for (size_t y = 0; y < h; y++) memcpy(dst + y * row, src + y * stride, row);
        written = (long)(row * h);
    }
    CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
    return written;
}

// ---------------------------------------------------------------------------
// A VideoToolbox round trip: `nframes` frames of the pattern (seed = frame
// index) are encoded up front, every one a key frame, and decoded one at a
// time on request. The decoder is the system's VTDecompressionSession, so its
// output buffers come from its own CVPixelBufferPool.
// ---------------------------------------------------------------------------
@interface ZcCodec : NSObject {
  @public
    NSMutableArray *samples; // CMSampleBufferRef
    VTDecompressionSessionRef decoder;
    int width, height;
    OSType fourcc;
    OSStatus lastStatus;
    BOOL hardwareEncoder, hardwareDecoder;
}
@end
@implementation ZcCodec
- (void)dealloc {
    if (decoder) {
        VTDecompressionSessionInvalidate(decoder);
        CFRelease(decoder);
    }
}
@end

static BOOL bool_property(VTSessionRef session, CFStringRef key) {
    CFTypeRef value = NULL;
    BOOL result = NO;
    if (VTSessionCopyProperty(session, key, NULL, &value) == noErr && value) {
        result = CFBooleanGetValue(value);
        CFRelease(value);
    }
    return result;
}

// codec: 'avc1' or 'hvc1'. fourcc: '420v' or 'x420'. metal_key: whether the
// decoder's output attributes carry kCVPixelBufferMetalCompatibilityKey.
// Returns a retained ZcCodec* (as void*), or NULL with *status set.
void *zc_codec_create(int w, int h, uint32_t codec, uint32_t fourcc, int nframes, int metal_key,
                      int32_t *status) {
    ZcCodec *c = [ZcCodec new];
    c->samples = [NSMutableArray new];
    c->width = w;
    c->height = h;
    c->fourcc = fourcc;
    int bits = bits_of(fourcc);

    VTCompressionSessionRef enc = NULL;
    OSStatus st = VTCompressionSessionCreate(NULL, w, h, codec, NULL, NULL, NULL, NULL, NULL, &enc);
    if (st != noErr) {
        *status = st;
        return NULL;
    }
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_RealTime, kCFBooleanFalse);
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_MaxKeyFrameInterval, (__bridge CFTypeRef) @1);
    // Generous: flat 64x64 blocks should survive almost untouched.
    long bitrate = (long)w * h * 30; // ~62 Mbit/s at 1080p
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_AverageBitRate, (__bridge CFTypeRef) @(bitrate));
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_ExpectedFrameRate, (__bridge CFTypeRef) @30);
    if (codec == kCMVideoCodecType_H264)
        VTSessionSetProperty(enc, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel);
    else
        VTSessionSetProperty(enc, kVTCompressionPropertyKey_ProfileLevel,
                             bits == 10 ? kVTProfileLevel_HEVC_Main10_AutoLevel : kVTProfileLevel_HEVC_Main_AutoLevel);
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
    VTSessionSetProperty(enc, kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
    VTCompressionSessionPrepareToEncodeFrames(enc);
    c->hardwareEncoder = bool_property(enc, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder);

    __block OSStatus encodeStatus = noErr;
    NSMutableArray *samples = c->samples;
    for (int i = 0; i < nframes; i++) {
        CVPixelBufferRef src = zc_make_filled(w, h, fourcc, i, 1);
        if (!src) {
            *status = -1;
            CFRelease(enc);
            return NULL;
        }
        st = VTCompressionSessionEncodeFrameWithOutputHandler(
            enc, src, CMTimeMake(i, 30), CMTimeMake(1, 30), NULL, NULL,
            ^(OSStatus s, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
              if (s != noErr) encodeStatus = s;
              else if (sample) @synchronized(samples) { [samples addObject:(__bridge id)sample]; }
            });
        CFRelease(src);
        if (st != noErr) {
            *status = st;
            CFRelease(enc);
            return NULL;
        }
    }
    VTCompressionSessionCompleteFrames(enc, kCMTimeInvalid);
    VTCompressionSessionInvalidate(enc);
    CFRelease(enc);
    if (encodeStatus != noErr || (int)samples.count != nframes) {
        *status = encodeStatus != noErr ? encodeStatus : -2;
        return NULL;
    }

    CMSampleBufferRef first = (__bridge CMSampleBufferRef)samples[0];
    CMVideoFormatDescriptionRef format = CMSampleBufferGetFormatDescription(first);
    NSMutableDictionary *attrs = [@{
        (id)kCVPixelBufferPixelFormatTypeKey : @(fourcc),
        (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
    } mutableCopy];
    if (metal_key) attrs[(id)kCVPixelBufferMetalCompatibilityKey] = @YES;
    st = VTDecompressionSessionCreate(NULL, format, NULL, (__bridge CFDictionaryRef)attrs, NULL, &c->decoder);
    if (st != noErr) {
        *status = st;
        return NULL;
    }
    c->hardwareDecoder =
        bool_property(c->decoder, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder);
    *status = 0;
    return (__bridge_retained void *)c;
}

// bit 0: hardware encoder, bit 1: hardware decoder.
int zc_codec_flags(void *codec) {
    ZcCodec *c = (__bridge ZcCodec *)codec;
    return (c->hardwareEncoder ? 1 : 0) | (c->hardwareDecoder ? 2 : 0);
}

size_t zc_codec_sample_size(void *codec, int index) {
    ZcCodec *c = (__bridge ZcCodec *)codec;
    return CMSampleBufferGetTotalSampleSize((__bridge CMSampleBufferRef)c->samples[index]);
}

// Decodes sample `index` synchronously. Returns a retained CVPixelBuffer.
CVPixelBufferRef zc_codec_decode(void *codec, int index, int32_t *status) {
    ZcCodec *c = (__bridge ZcCodec *)codec;
    __block CVPixelBufferRef result = NULL;
    __block OSStatus callbackStatus = noErr;
    OSStatus st = VTDecompressionSessionDecodeFrameWithOutputHandler(
        c->decoder, (__bridge CMSampleBufferRef)c->samples[index], 0, NULL,
        ^(OSStatus s, VTDecodeInfoFlags flags, CVImageBufferRef image, CMTime pts, CMTime duration) {
          callbackStatus = s;
          if (s == noErr && image) result = (CVPixelBufferRef)CFRetain(image);
        });
    if (st == noErr) st = VTDecompressionSessionWaitForAsynchronousFrames(c->decoder);
    *status = st != noErr ? st : callbackStatus;
    return result;
}

void zc_codec_destroy(void *codec) {
    ZcCodec *c = (__bridge_transfer ZcCodec *)codec;
    (void)c; // released by ARC at the end of this scope
}

// ---------------------------------------------------------------------------
// CVMetalTextureCache (declared for Objective-C only in the SDK headers).
// ---------------------------------------------------------------------------
void *zc_cache_create(void *mtl_device, int32_t *status) {
    CVMetalTextureCacheRef cache = NULL;
    *status = CVMetalTextureCacheCreate(NULL, NULL, (__bridge id<MTLDevice>)mtl_device, NULL, &cache);
    return cache;
}

// Returns the id<MTLTexture> (+1, the caller owns it) and, in *cv_texture, the
// CVMetalTexture (+1) that the header says to keep while the image is in use.
void *zc_cache_texture(void *cache, CVPixelBufferRef pb, uint64_t mtl_pixel_format, int plane,
                       void **cv_texture, int32_t *status) {
    CVMetalTextureRef texture = NULL;
    *status = CVMetalTextureCacheCreateTextureFromImage(
        NULL, (CVMetalTextureCacheRef)cache, pb, NULL, (MTLPixelFormat)mtl_pixel_format,
        CVPixelBufferGetWidthOfPlane(pb, plane), CVPixelBufferGetHeightOfPlane(pb, plane), plane, &texture);
    if (*status != kCVReturnSuccess || !texture) return NULL;
    id<MTLTexture> mtl = CVMetalTextureGetTexture(texture);
    *cv_texture = texture;
    return (__bridge_retained void *)mtl;
}

void zc_cache_flush(void *cache) { CVMetalTextureCacheFlush((CVMetalTextureCacheRef)cache, 0); }

// ---------------------------------------------------------------------------
// Runs `callback(context)` when `object` (any Objective-C object, here an
// MTLTexture) is deallocated: an associated object whose -dealloc calls it.
// ---------------------------------------------------------------------------
@interface ZcDeallocHook : NSObject {
  @public
    void (*callback)(void *);
    void *context;
}
@end
@implementation ZcDeallocHook
- (void)dealloc {
    if (callback) callback(context);
}
@end

static char kZcHookKey;
void zc_on_dealloc(void *object, void (*callback)(void *), void *context) {
    ZcDeallocHook *hook = [ZcDeallocHook new];
    hook->callback = callback;
    hook->context = context;
    objc_setAssociatedObject((__bridge id)object, &kZcHookKey, hook, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}
