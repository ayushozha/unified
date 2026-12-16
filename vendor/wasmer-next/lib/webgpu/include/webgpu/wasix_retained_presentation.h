#ifndef WASMER_WEBGPU_WASIX_RETAINED_PRESENTATION_H
#define WASMER_WEBGPU_WASIX_RETAINED_PRESENTATION_H

#include <webgpu/webgpu.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Optional Wasmer extension for a trusted renderer. A capabilities result of
 * zero selects ordinary wgpuSurfacePresent, including on headless and browser
 * hosts. Native embedders opt in with renderer_retained_presentation. */
#define WGPU_RETAINED_PRESENTATION_LAYERS_RGBA8 1u
#define WGPU_RETAINED_PRESENTATION_MAX_LAYERS 4096u

typedef enum WGPURetainedPresentationLayerKind {
    WGPURetainedPresentationLayerKind_Color = 0,
    WGPURetainedPresentationLayerKind_LinearTexture = 1,
    WGPURetainedPresentationLayerKind_NearestTexture = 2,
} WGPURetainedPresentationLayerKind;

/* (node, item) identifies one layer. All geometry uses top-left window
 * coordinates in logical points. The source rect is in normalized texture
 * coordinates, color in unpremultiplied sRGB. Backing pixels are premultiplied
 * RGBA8. Retained layers overlay the standard surface. For opaque output,
 * include an opaque base color layer. Color layers use a null texture.
 * Texture layers use an owned backing whose WebGPU writes have completed
 * and which becomes immutable once published. */
typedef struct WGPURetainedPresentationLayer {
    uint64_t node;
    uint64_t item;
    WGPUTexture texture;
    uint32_t kind; /* WGPURetainedPresentationLayerKind */
    float x;
    float y;
    float width;
    float height;
    float clipX;
    float clipY;
    float clipWidth;
    float clipHeight;
    float sourceX;
    float sourceY;
    float sourceWidth;
    float sourceHeight;
    float red;
    float green;
    float blue;
    float alpha;
} WGPURetainedPresentationLayer;

/* generation and revision are nonzero. A generation greater than the most
 * recently accepted one starts a new scene. baseRevision=0 replaces the
 * complete back-to-front list. Otherwise it must match the current revision
 * within the same generation, and updates only existing keys without
 * changing order. revision must increase within a generation. scale is
 * pixels per logical point. layerCount must be nonzero. reserved must be zero. */
typedef struct WGPURetainedPresentationTransaction {
    uint64_t generation;
    uint64_t baseRevision;
    uint64_t revision;
    uint32_t layerCount;
    const WGPURetainedPresentationLayer *layers;
    float scale;
    uint32_t reserved;
} WGPURetainedPresentationTransaction;

#if defined(__wasm32__)
#ifdef __cplusplus
static_assert(sizeof(WGPURetainedPresentationLayer) == 88, "WGPURetainedPresentationLayer");
static_assert(sizeof(WGPURetainedPresentationTransaction) == 40, "WGPURetainedPresentationTransaction");
#else
_Static_assert(sizeof(WGPURetainedPresentationLayer) == 88, "WGPURetainedPresentationLayer");
_Static_assert(sizeof(WGPURetainedPresentationTransaction) == 40, "WGPURetainedPresentationTransaction");
#endif

typedef enum WGPURetainedPresentationOperation {
    WGPURetainedPresentationOperation_Capabilities = 0,
    WGPURetainedPresentationOperation_CreateBacking = 1,
    WGPURetainedPresentationOperation_Commit = 2,
    WGPURetainedPresentationOperation_Detach = 3,
    WGPURetainedPresentationOperation_BackingIsWritable = 4,
} WGPURetainedPresentationOperation;

uint32_t wgpuRetainedPresentationRequest(uint32_t operation, uint32_t object,
    uint32_t argument, uint32_t extra)
    __attribute__((import_module("wasmer_webgpu_v0"),
        import_name("wgpuRetainedPresentationRequest")));

static inline uint32_t wgpuRetainedPresentationGetCapabilities(WGPUSurface surface, WGPUDevice device)
{
    return wgpuRetainedPresentationRequest(WGPURetainedPresentationOperation_Capabilities,
        (uintptr_t)surface, (uintptr_t)device, 0);
}

/* Returns an ordinary caller-owned WGPUTexture, or NULL. */
static inline WGPUTexture wgpuRetainedPresentationCreateBacking(WGPUDevice device, uint32_t width, uint32_t height)
{
    return (WGPUTexture)(uintptr_t)wgpuRetainedPresentationRequest(
        WGPURetainedPresentationOperation_CreateBacking, (uintptr_t)device, width, height);
}

/* Returns 1 if accepted. Rejection leaves the current scene unchanged. */
static inline uint32_t wgpuRetainedPresentationCommit(WGPUSurface surface, const WGPURetainedPresentationTransaction *transaction)
{
    return wgpuRetainedPresentationRequest(WGPURetainedPresentationOperation_Commit,
        (uintptr_t)surface, (uintptr_t)transaction, 0);
}

static inline void wgpuRetainedPresentationDetach(WGPUSurface surface)
{
    (void)wgpuRetainedPresentationRequest(WGPURetainedPresentationOperation_Detach, (uintptr_t)surface, 0, 0);
}

/* A published backing stays immutable for its remaining lifetime. */
static inline uint32_t wgpuRetainedPresentationBackingIsWritable(WGPUTexture backing)
{
    return wgpuRetainedPresentationRequest(WGPURetainedPresentationOperation_BackingIsWritable,
        (uintptr_t)backing, 0, 0);
}
#endif

#ifdef __cplusplus
}
#endif
#endif
