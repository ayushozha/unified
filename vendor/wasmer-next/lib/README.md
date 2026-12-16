# Product and WASIX crates

The engine (compilers, VM and the `wasmer` Rust API) is an external dependency,
`wasmerio/wasmer-engine`, and the kernel lives in the separate [`wlk/`](../wlk/README.md)
workspace. This directory holds the rest. A crate's prefix names its layer and its
directory is the package name without the prefix; see
[docs/architecture/overview.md](../docs/architecture/overview.md#crate-names).

| Directory | Package | What it is |
| --- | --- | --- |
| `wasix/runtime` | `wasix-runtime` | The embedding facade: assembles kernel, drivers and exec, and boots a `Machine` |
| `wasix/exec` | `wasix-exec` | Runs WASIX tasks on the engine: import shims, instances, suspension, fork |
| `wasix/load` | `wasix-load` | Module identity, cache keys and the module cache |
| `wasix/dylink` | `wasix-dylink` | Side-module loading and linking |
| `wasix/codegen` | `wasix-codegen` | The canonical ABI in WIT and its generator |
| `wasix/v1-adapter` | `wasix-v1-adapter` | Serves the WASIX v1 and WASI preview1 ABI on the kernel |
| `wasix/v1-types` | `wasix-v1-types` | WASIX v1 type definitions, used by the v1 adapter's layout tests |
| `c-api-wasix` | `wasmer-c-api-wasix` | The product `libwasmer`: the engine's wasm-c-api with WASI served by WASIX |
| `c-api-imports-extension` | `wasmer-c-api-imports-extension` | The `wasm_c_api_v0` import extension |
| `cli` | `wasmer-cli` | The `wasmer` and `wasmer-headless` binaries |
| `sdk/native`, `sdk/uniffi`, `sdk/js` | `wasmer-sdk`, `wasmer-sdk-uniffi`, `wasmer-sdk-js` | The native SDK and its bindings |
| `swift` | `wasmer-swift` | Swift embedding |
| `extension` | `wasmer-extension` | The runtime-neutral instance extension trait |
| `asyncify` | `wasmer-asyncify` | Drives asyncify-instrumented modules on the engine |
| `module-cache` | `wasmer-module-cache` | Caches compiled modules (the engine's `wasmer-cache` is separate) |
| `package`, `package-sdk` | `wasmer-package`, `wasmer-package-sdk` | WebC packages; registry and Edge functionality |
| `config`, `backend-api` | `wasmer-config`, `wasmer-backend-api` | `wasmer.toml` and `app.yaml` formats; the Wasmer backend API client |
| `napi`, `gui`, `webgpu`, `media` | `wasmer-napi`, `wasmer-gui`, `wasmer-webgpu`, `wasmer-media` | Submodules: N-API and experimental host APIs |
