#include "wgpu_test.h"
#include <webgpu/wasix_retained_presentation.h>

_Static_assert(offsetof(WGPURetainedPresentationTransaction, generation) == 0, "generation");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, baseRevision) == 8, "baseRevision");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, revision) == 16, "revision");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, layerCount) == 24, "layerCount");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, layers) == 28, "layers");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, scale) == 32, "scale");
_Static_assert(offsetof(WGPURetainedPresentationTransaction, reserved) == 36, "reserved");
_Static_assert(offsetof(WGPURetainedPresentationLayer, node) == 0, "node");
_Static_assert(offsetof(WGPURetainedPresentationLayer, item) == 8, "item");
_Static_assert(offsetof(WGPURetainedPresentationLayer, texture) == 16, "texture");
_Static_assert(offsetof(WGPURetainedPresentationLayer, kind) == 20, "kind");
_Static_assert(offsetof(WGPURetainedPresentationLayer, x) == 24, "destination");
_Static_assert(offsetof(WGPURetainedPresentationLayer, clipX) == 40, "clip");
_Static_assert(offsetof(WGPURetainedPresentationLayer, sourceX) == 56, "source");
_Static_assert(offsetof(WGPURetainedPresentationLayer, red) == 72, "color");

int main(void) {
    const WGPURetainedPresentationTransaction transaction = {0};
    CHECK(wgpuRetainedPresentationGetCapabilities(NULL, NULL) == 0);
    CHECK(wgpuRetainedPresentationCreateBacking(NULL, 4, 4) == NULL);
    CHECK(wgpuRetainedPresentationCommit(NULL, &transaction) == 0);
    CHECK(wgpuRetainedPresentationBackingIsWritable(NULL) == 1);
    wgpuRetainedPresentationDetach(NULL);
    return 0;
}
