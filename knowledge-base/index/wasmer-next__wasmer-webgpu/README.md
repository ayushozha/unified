# Crate Index: `wasmer-webgpu` (`vendor/wasmer-next/lib/webgpu`)

- **Source tree:** `wasmer-next` · **Files:** `59` · **Lines:** `31864` · **Functions:** `2207` (`656` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi/api.gen.rs` | 2115 | 398 (1) | — | Raw imports named after the `global` functions of webgpu.h. |
| `src/abi/enums.gen.rs` | 2362 | 216 (54) | — | `WGPUAdapterType` |
| `src/abi/imports.gen.rs` | 219 | 0 (0) | — | Name and core wasm signature of every import, in registration order. |
| `src/abi/mod.rs` | 490 | 44 (35) | `panics` | The guest ABI: how `webgpu.h` looks from inside a wasm32 module. |
| `src/abi/structs.gen.rs` | 2319 | 105 (19) | — | Longest `nextInChain` list the host follows. |
| `src/bin/webgpu_wasmer.rs` | 185 | 7 (0) | — | `webgpu_wasmer <module.wasm> [args...]`: runs a WASIX module with WebGPU. |
| `src/cli.rs` | 185 | 11 (2) | `locks`, `panics` | Runs a WASIX module with the WebGPU imports installed. |
| `src/ctx.rs` | 637 | 35 (24) | `unsafe`, `locks`, `panics` | Embedder-facing configuration and the extension that hands WebGPU |
| `src/dawn/adapter.rs` | 190 | 9 (9) | `unsafe` | `WGPUAdapter`: limits, and the info the shim owns as a blob. |
| `src/dawn/buffer.rs` | 459 | 15 (12) | `unsafe`, `locks` | `WGPUBuffer`. |
| `src/dawn/callbacks.rs` | 481 | 17 (11) | `unsafe`, `locks` | Dawn's callbacks, turned into the event records the guest shim collects. |
| `src/dawn/dawn_ext.rs` | 58 | 3 (3) | `unsafe` | The few parts of Dawn's API beyond webgpu.h that the host uses. Their |
| `src/dawn/device.rs` | 541 | 16 (11) | `unsafe`, `locks` | `WGPUDevice` and its queue. |
| `src/dawn/ffi.gen.rs` | 2396 | 295 (204) | `unsafe` | The native webgpu.h, as Dawn implements it. |
| `src/dawn/forward.gen.rs` | 1443 | 174 (0) | `unsafe` | The Dawn host's imports. Most forward to the C function of the same name; |
| `src/dawn/instance.rs` | 261 | 9 (8) | `unsafe` | `WGPUInstance`, the global functions, and adapter requests. |
| `src/dawn/lower.gen.rs` | 1087 | 77 (4) | — | Decoded guest structs (`crate::abi::structs`) to native ones (`super::ffi`). |
| `src/dawn/lower.rs` | 230 | 18 (15) | — | Turning decoded guest values into native ones, for one call. |
| `src/dawn/mod.rs` | 383 | 25 (17) | `unsafe`, `tables`, `locks` | The native host on [Dawn](https://dawn.googlesource.com/dawn), Chromium's |
| `src/dawn/no_surface.rs` | 96 | 9 (9) | — | `WGPUSurface` without the `surfaces` feature: the embedder offers no |
| `src/dawn/queue.rs` | 186 | 7 (6) | `unsafe` | `WGPUQueue` uploads, and immediate data of passes and bundles: calls whose |
| `src/dawn/retained.rs` | 121 | 7 (4) | `unsafe` | Imports an IOSurface into Dawn for retained presentation. |
| `src/dawn/shim.rs` | 728 | 32 (1) | `unsafe` | The imports that exist only for the guest shim: starting asynchronous |
| `src/dawn/surface.rs` | 973 | 20 (10) | `unsafe`, `locks` | `WGPUSurface`. |
| `src/dawn/tests.rs` | 756 | 26 (0) | `unsafe`, `locks`, `panics` | What the Dawn host decides by itself, tested without a GPU: lowering guest |
| `src/dawn/texture.rs` | 244 | 9 (8) | `unsafe` | `WGPUTexture`: creation under the GPU memory budget, and destruction. |
| `src/env.rs` | 54 | 2 (2) | — | Per-instance state behind the WebGPU imports. |
| `src/extension.rs` | 103 | 6 (0) | — | WebGPU as an instance extension. |
| `src/lib.rs` | 157 | 7 (2) | `panics` | WebGPU (`webgpu.h`) for WASIX guests running on Wasmer. |
| `src/native/events.rs` | 330 | 22 (15) | `locks`, `panics` | Completed asynchronous work, waiting for the guest to collect it. |
| `src/native/limit_tiers.rs` | 558 | 14 (3) | `panics` | Limit tiers: an adapter's limits rounded down to a few steps, for an |
| `src/native/mod.rs` | 419 | 24 (12) | `locks`, `panics` | What the native hosts share, whichever GPU library implements WebGPU for |
| `src/native/retained.rs` | 184 | 11 (7) | `unsafe` | The macOS retained presentation contract shared by Dawn and wgpu. |
| `src/native/table.rs` | 229 | 19 (7) | `panics` | The handle table: the guest's opaque `WGPU*` values, and what they refer to. |
| `src/retained_presentation.rs` | 402 | 10 (3) | `panics` | Optional retained presentation for WebGPU-backed windows. |
| `src/surface.rs` | 136 | 11 (3) | `locks` | Where guest surfaces present to. |
| `src/web/mod.rs` | 378 | 13 (2) | `unsafe` | The browser backend. |
| `src/wgpu/adapter.rs` | 139 | 9 (5) | — | `WGPUAdapter`. |
| `src/wgpu/async_pipeline.rs` | 757 | 28 (4) | `panics` | `wgpuDeviceCreate{Compute,Render}PipelineAsync` on a compiler lane. |
| `src/wgpu/bind.rs` | 374 | 17 (4) | — | Bind group layouts, bind groups, pipeline layouts and samplers. |
| `src/wgpu/buffer.rs` | 360 | 17 (5) | `locks` | `WGPUBuffer`. |
| `src/wgpu/convert.rs` | 722 | 48 (45) | — | Conversions between the C API's enums and structs and wgpu's. |
| `src/wgpu/device.rs` | 377 | 31 (7) | `locks`, `panics` | `WGPUDevice`. |
| `src/wgpu/encoder.rs` | 606 | 27 (3) | `locks` | Command encoders and command buffers. |
| `src/wgpu/instance.rs` | 139 | 8 (1) | — | `WGPUInstance` and the global functions. |
| `src/wgpu/mod.rs` | 303 | 21 (14) | `tables`, `locks`, `panics` | The native host: every WebGPU import, implemented on [`wgpu`]. |
| `src/wgpu/pass.rs` | 993 | 61 (1) | `locks` | Compute passes, render passes and render bundle encoders. |
| `src/wgpu/pipeline.rs` | 403 | 20 (7) | — | Compute and render pipelines. |
| `src/wgpu/pipeline_worker.rs` | 578 | 27 (9) | `locks`, `panics` | A single lazy compiler lane. Only owned, Send inputs enter this module. |
| `src/wgpu/queue.rs` | 145 | 7 (1) | — | `WGPUQueue`. |
| `src/wgpu/retained.rs` | 124 | 5 (3) | `unsafe`, `panics` | Imports an IOSurface into wgpu's Metal backend for retained presentation. |
| `src/wgpu/scopes.rs` | 111 | 7 (4) | `panics` | WebGPU error scopes. |
| `src/wgpu/shader.rs` | 128 | 5 (2) | — | `WGPUShaderModule`. |
| `src/wgpu/shim.rs` | 773 | 31 (0) | `panics` | The imports that exist only for the guest shim: starting asynchronous |
| `src/wgpu/surface.rs` | 775 | 24 (4) | `unsafe`, `locks`, `panics` | `WGPUSurface`. |
| `src/wgpu/table.rs` | 104 | 3 (1) | — | What the wgpu host keeps behind a handle (see `crate::native::table`). |
| `src/wgpu/texture.rs` | 373 | 32 (4) | — | Textures, texture views, query sets and the (uncreatable) external texture. |
| `src/wgpu/upload.rs` | 1102 | 38 (5) | `locks`, `panics` | Large `wgpuQueueWriteTexture` uploads through reused staging buffers. |
| `src/window.rs` | 383 | 18 (4) | `locks` | Native windows for guest surfaces (the `window` feature). |
