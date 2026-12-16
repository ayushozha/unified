#include <webgpu/webgpu.h>

_Static_assert(WGPUFeatureName_SharedTextureMemoryIOSurface == 0x00050024, "SharedTextureMemoryIOSurface");
_Static_assert(WGPUFeatureName_SharedFenceMTLSharedEvent == 0x0005002A, "SharedFenceMTLSharedEvent");

WGPUTexture wasmer_dawn_import_retained_texture(WGPUDevice device, void *surface, void **memory_out)
{
    WGPUSharedTextureMemoryIOSurfaceDescriptor iosurface = WGPU_SHARED_TEXTURE_MEMORY_IO_SURFACE_DESCRIPTOR_INIT;
    iosurface.ioSurface = surface;
    WGPUSharedTextureMemoryDescriptor descriptor = WGPU_SHARED_TEXTURE_MEMORY_DESCRIPTOR_INIT;
    descriptor.nextInChain = &iosurface.chain;
    WGPUSharedTextureMemory memory = wgpuDeviceImportSharedTextureMemory(device, &descriptor);
    WGPUSharedTextureMemoryProperties backing = WGPU_SHARED_TEXTURE_MEMORY_PROPERTIES_INIT;
    WGPUTextureUsage usage = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_TextureBinding
        | WGPUTextureUsage_CopySrc | WGPUTextureUsage_CopyDst;
    if (!memory || wgpuSharedTextureMemoryGetProperties(memory, &backing) != WGPUStatus_Success
        || backing.format != WGPUTextureFormat_RGBA8Unorm || (backing.usage & usage) != usage) {
        if (memory)
            wgpuSharedTextureMemoryRelease(memory);
        return NULL;
    }

    WGPUTextureDescriptor textureDescriptor = WGPU_TEXTURE_DESCRIPTOR_INIT;
    textureDescriptor.usage = usage;
    textureDescriptor.dimension = WGPUTextureDimension_2D;
    textureDescriptor.size = backing.size;
    textureDescriptor.format = backing.format;
    WGPUTexture texture = wgpuSharedTextureMemoryCreateTexture(memory, &textureDescriptor);
    WGPUSharedTextureMemoryBeginAccessDescriptor begin = WGPU_SHARED_TEXTURE_MEMORY_BEGIN_ACCESS_DESCRIPTOR_INIT;
    if (!texture || wgpuSharedTextureMemoryBeginAccess(memory, texture, &begin) != WGPUStatus_Success) {
        if (texture)
            wgpuTextureRelease(texture);
        wgpuSharedTextureMemoryRelease(memory);
        return NULL;
    }
    *memory_out = memory;
    return texture;
}

void wasmer_dawn_release_retained_texture(WGPUSharedTextureMemory memory, WGPUTexture texture)
{
    WGPUSharedTextureMemoryEndAccessState end = WGPU_SHARED_TEXTURE_MEMORY_END_ACCESS_STATE_INIT;
    wgpuSharedTextureMemoryEndAccess(memory, texture, &end);
    wgpuSharedTextureMemoryEndAccessStateFreeMembers(end);
    wgpuTextureRelease(texture);
    wgpuSharedTextureMemoryRelease(memory);
}
