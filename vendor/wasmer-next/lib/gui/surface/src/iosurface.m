#import <CoreGraphics/CoreGraphics.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

IOSurfaceRef wasmer_gui_surface_iosurface_create(uint32_t width, uint32_t height, bool zeroed)
{
    @autoreleasepool {
        NSDictionary *properties = @{
            (__bridge NSString *)kIOSurfaceWidth: @(width),
            (__bridge NSString *)kIOSurfaceHeight: @(height),
            (__bridge NSString *)kIOSurfacePixelFormat: @(kCVPixelFormatType_32RGBA),
            (__bridge NSString *)kIOSurfaceBytesPerElement: @4,
        };
        IOSurfaceRef surface = IOSurfaceCreate((__bridge CFDictionaryRef)properties);
        if (!surface)
            return NULL;
        CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CFPropertyListRef colorSpaceProperties = colorSpace ? CGColorSpaceCopyPropertyList(colorSpace) : NULL;
        if (colorSpace)
            CGColorSpaceRelease(colorSpace);
        if (!colorSpaceProperties) {
            CFRelease(surface);
            return NULL;
        }
        IOSurfaceSetValue(surface, kIOSurfaceColorSpace, colorSpaceProperties);
        CFRelease(colorSpaceProperties);

        if (zeroed) {
            if (IOSurfaceLock(surface, 0, NULL) != kIOReturnSuccess) {
                CFRelease(surface);
                return NULL;
            }
            void *base = IOSurfaceGetBaseAddress(surface);
            if (base)
                memset(base, 0, IOSurfaceGetAllocSize(surface));
            if (IOSurfaceUnlock(surface, 0, NULL) != kIOReturnSuccess || !base) {
                CFRelease(surface);
                return NULL;
            }
        }
        return surface;
    }
}

void wasmer_gui_surface_iosurface_release(IOSurfaceRef surface)
{
    CFRelease(surface);
}
