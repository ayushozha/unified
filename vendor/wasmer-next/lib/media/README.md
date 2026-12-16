# wasmer-media

Experimental host audio and video for WASIX guests. The C header declares the 68 `wasmer_media_v0` imports proposed in [Nauta PR #9](https://github.com/wasmerio/nauta-src/pull/9). Codecs accept individual compressed access units. Guests poll for results and own demuxing, MSE, playback policy and presentation.

- **Chrome** runs WebCodecs in a dedicated worker. A shared-memory transport delivers completions to the guest worker. Browser audio uses an AudioWorklet and a bounded PCM ring. A dedicated port can publish `VideoFrame` objects to the WebGPU device owner.
- **macOS** has VideoToolbox AVC/HEVC and AudioToolbox AAC-LC/Opus adapters. Wasmer guests can use native video decoding, audio decoding and CoreAudio playback with the opt-in `apple-host` feature. The CoreAudio output adapter uses the default device, accepts interleaved PCM and estimates heard frames from CoreAudio timestamps and device latency.
- **Native Wasmer** has checked import registration, a disabled host and a deterministic headless host with synthetic video and audio decoders and a manual-clock audio sink.

The ABI is experimental. The [implementation and evidence](docs/implementation.md) records the Nauta migration, current coverage and measurement gates. The original [design](docs/plans/wasmer-media.md) and [research](docs/research/wasmer-media-2026-11-11/README.md) are included.

## Check the build

```sh
python3 codegen/gen.py --check
clang --target=wasm32 -ffreestanding -Iinclude -fsyntax-only tests/abi_check.gen.c
cargo test --locked --features wasmer-runtime

# macOS with the Xcode command-line tools
cargo test --locked --features apple-host
make -C native/apple test
make -C native/coreaudio test

# The browser extension, in Node, with wasm-bindgen-test-runner on PATH
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --target wasm32-unknown-unknown --no-default-features --features js --test browser

# Chrome and wasm-tools on PATH
npm ci
npm test

# Also compile the MP4 parser from a Nauta checkout and decode its fixtures.
NAUTA_SRC=/path/to/nauta-src NAUTA_REF=main npm run test:output
```

The fixture check uses a C++20 compiler and the two WPT assets carried over from Nauta. The AVC test gives Chrome a padded coded bound and checks the visible 320×240 picture. The AAC fixture contains 88 access units and produced 87 decoded blocks in Chrome 157. `WASM_TOOLS`, `CHROME_CHANNEL` and `CXX` can override the test tools.

## Embed the browser host

Serve the page and workers with COOP `same-origin` and COEP `require-corp`. On the page, call `startBrowserMedia()` from `browser/media-page.mjs`, then transfer each `scope.connect()` result's port to its guest worker. In the guest worker, pass the connection and a `WebAssembly.Memory` or getter to `connectBrowserMedia()` from `browser/media-guest.mjs`. Merge its `imports` into the guest's import object before instantiating. A Wasm start function that uses media memory needs imported memory so the host can access it at startup.

A Rust embedder that instantiates guests through instance extensions, such as a WASIX v2 machine compiled to wasm32 with wasm-bindgen, registers `browser::BrowserMediaExtension` (feature `js`, with default features off). Each instance's imports then come from a hook that every Worker that instantiates guests installs before it loads the wasm-bindgen module: `__wasmerMediaCreateImports(scope, memory, interrupted)`, which answers `{ imports, setMemory, close }`. Pass `interrupted` on to `connectBrowserMedia()` or `createBrowserMediaImports()`, so that a guest waiting for media events still sees its signals. Where the hook is missing or answers `null`, guests are told media is unavailable. See `src/browser.rs`.

The optional `imagePort` connects the media worker to a GPU owner. On the owner, create a scope with `createExternalImages()`, register a `GPUDevice`, then attach the other port with `acceptRemoteImages()`. The embedder supplies the device target to the guest and uses the registry to perform the texture copy. The standalone bridge is available now. Wiring the WebGPU sibling's Wasm imports and Nauta's shared GPU owner is part of the consumer migration.

## Embed the native host

With `wasmer-runtime`, call `runtime::register` with a Wasmer module and a shared `runtime::Handler`. Supply imported memory or bind exported memory before the guest starts using media. `runtime::Disabled` supplies stubs and `headless::Headless` provides deterministic test behavior. Embedders that select a backend on their own Wasmer dependency can set `default-features = false` on `wasmer-media`.

On macOS, enable `apple-host` and register `apple::AppleMedia::default()` for VideoToolbox decoding, AudioToolbox decoding and CoreAudio playback. Use `AppleMedia::with_event_waker` to signal the application's event loop from media workers and guest calls that queue events. Native encoders are available as standalone adapters. The macOS adapters use system frameworks.
