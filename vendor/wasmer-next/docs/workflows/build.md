# Building from source

The root `Makefile` is the reference for how the product is built. Its targets
detect the available compiler backends, pass the right Cargo features, and print
what they enabled. When this document and the `Makefile` disagree, the `Makefile`
wins.

## Toolchain

| Tool | Version | Where it is pinned |
| --- | --- | --- |
| Rust (product workspace) | 1.99 | [`rust-toolchain.toml`](../../rust-toolchain.toml) |
| Rust (WLK workspace) | 1.96 | [`wlk/rust-toolchain.toml`](../../wlk/rust-toolchain.toml) |
| LLVM, for the LLVM backend | 23.1.x exactly | `LLVM_SYS_231_PREFIX` in the `Makefile` |
| wasix-libc sysroot and WASIX Rust toolchain used by CI | see file | [`.github/ci-constants.env`](../../.github/ci-constants.env) |
| LLVM, wasm-tools and Linux UAPI headers for the guest libc | see file | [`guest/libc/wasixv2/toolchain.env`](../../guest/libc/wasixv2/toolchain.env) |

Install Rust with [rustup](https://rustup.rs/); it selects the pinned toolchain
automatically in each workspace. On Windows, also install Visual Studio (for the
MSVC linker) and Git for Windows.

The engine LLVM (23) and the LLVM that compiles WASIX v2 guests (the wasix-org
fork, see [Guest libc sysroots](#guest-libc-sysroots)) are unrelated; you need
the first only for the LLVM backend and the second only to build guest programs.

## Getting the sources

The product workspace needs four submodules: `lib/napi`, `lib/gui`,
`lib/webgpu` and `lib/media`. `lib/gui`, `lib/webgpu` and `lib/media` are
private repositories, so your Git credentials need access to them.

```bash
git clone --recurse-submodules=lib/napi --recurse-submodules=lib/gui \
  --recurse-submodules=lib/webgpu --recurse-submodules=lib/media \
  https://github.com/wasmerio/wasmer-next.git
```

In an existing clone:

```bash
git submodule update --init --recursive -- lib/napi lib/gui lib/webgpu lib/media
```

The remaining submodules are test fixtures marked `update = none` in
`.gitmodules`, so they are opt-in: `wasmer-test-files` and the upstream suites
under `tests/wasix/upstream/`. The Makefile targets that need them check them
out; see [testing.md](testing.md) and [wasix-suite.md](wasix-suite.md).

The engine (`wasmer`, `wasmer-compiler-*`, `wasmer-vm`, ...) is not in this
repository. It is a Git dependency on wasmerio/wasmer-engine, locked by
`Cargo.lock`, which Cargo fetches on the first build. Fetch configuration,
credentials and patching the engine locally are covered in
[engine-development.md](engine-development.md).

## Building the CLI

```bash
make build-wasmer             # release binary at target/release/wasmer
make build-wasmer-debug       # debug binary with tokio-console support
make check                    # cargo check of the CLI and the C API
```

`make build-wasmer-debug` sets `--cfg tokio_unstable` and the CLI's
`tokio-subscriber` feature. For fast iteration on one crate, call Cargo directly
with an explicit backend:

```bash
cargo build -p wasmer-cli --features cranelift
cargo run -p wasmer-cli --features cranelift -- run file.wasm
```

For a workspace build, qualify the backend as `--features wasmer-cli/cranelift`
to select the CLI feature explicitly.

For reproducible builds, set `WASMER_REPRODUCIBLE_BUILD=1`. The CLI's build
script (`lib/cli/build.rs`) then omits the `commit-date:` line from
`wasmer --version -v`. On MSVC targets the same script links the CLI with an
8 MiB main-thread stack, because the CLI drives WASIX on its main thread, where
`RUST_MIN_STACK` has no effect.

## Compiler backends

Every make target prints an `Enabled Compilers:` banner. Read it: the `Makefile`
silently leaves out backends it cannot detect. Each backend has an `ENABLE_*`
variable. On Unix, `0` disables detection and `1` explicitly requests the
backend. Windows release builds select V8 separately.

| Backend | Variable | Autodetected when |
| --- | --- | --- |
| Cranelift | `ENABLE_CRANELIFT` | always, except on Windows |
| LLVM | `ENABLE_LLVM` | `llvm-config-23` is on `PATH`, or `llvm-config` reports version 23 |
| Singlepass | `ENABLE_SINGLEPASS` | Linux, macOS or FreeBSD on x86-64 or aarch64 |
| V8 | `ENABLE_V8` | never; set `ENABLE_V8=1` (V8 is not listed in the banner) |

```bash
ENABLE_LLVM=0 make build-wasmer        # skip LLVM
ENABLE_V8=1 make build-wasmer          # add V8; the build downloads prebuilt V8
make build-wasmer-v8                   # V8 as the only backend
```

### LLVM

The LLVM backend needs LLVM 23.1. Make omits it when autodetection finds
no matching installation. Install it from
your distribution, with Homebrew on macOS, or from the
[LLVM releases](https://github.com/llvm/llvm-project/releases). For a
nonstandard installation, make the tools visible to Make and the libraries
visible to `llvm-sys`:

```bash
export LLVM_SYS_231_PREFIX=/path/to/llvm-23.1
export PATH="$LLVM_SYS_231_PREFIX/bin:$PATH"
```

With `ENABLE_LLVM=1` the `Makefile` uses the `llvm-config` on `PATH`. CI installs
the official LLVM 23.1.5 release tarballs on glibc Linux and Homebrew's `llvm`
formula on Apple Silicon macOS, matching wasmer-engine; no Wasmer custom LLVM
build is used. The LLVM backend is never built on Windows.

### Windows

On Windows the `Makefile` builds the CLI with V8 as its only backend
(`--no-default-features --features v8`), and the C API with `v8-default`.
Cranelift, Singlepass and LLVM are not built there.

## Optional guest APIs: GUI, WebGPU, media and N-API

These are Cargo features of `wasmer-cli` (see `lib/cli/Cargo.toml`). A binary
built with them offers the API to guests only when the run asks for it, except
N-API, which a module gets by importing it. Their runtime behavior is described in
[extensions.md](../architecture/extensions.md).

| Cargo feature | `wasmer run` option | Gives guests |
| --- | --- | --- |
| `gui` | `--experimental-gui` | `wasmer/gui.h`, with offscreen windows |
| `gui-window` | `--experimental-gui` | the same, with windows on the desktop; implies `gui` and `webgpu` |
| `webgpu` | `--experimental-webgpu` | `webgpu.h`, with offscreen surfaces |
| `webgpu-window` | `--experimental-webgpu` | the same, with surfaces in windows |
| `media` | `--experimental-media` | `wasmer/media.h`; only macOS has a host, elsewhere calls report not implemented |
| `napi-v8` | none (`--experimental-napi` forces it) | N-API (`napi`, `napi_extension_wasmer_v0`) on V8; the build downloads prebuilt V8 |

`webgpu` (and so `gui-window`) needs a build of Dawn. Make one with
`make -C lib/webgpu dawn`, or set `WASMER_WEBGPU_DAWN_DIR` to the absolute path of
a Dawn install of the revision `lib/webgpu` pins (see `lib/webgpu/docs/dawn.md`).

```bash
cargo build -p wasmer-cli --features cranelift,gui-window,webgpu-window,media
```

`lib/webgpu` is excluded from the Cargo workspace, whose members build without
Dawn; run Cargo in its directory to test it.

`make build-wasmer` adds `webgpu-window` when `ENABLE_WEBGPU` is `1` or `true`,
`gui-window` (`gui` without WebGPU) for `ENABLE_GUI`, and `media` for
`ENABLE_MEDIA`. Release builds set all three, and build Dawn in CI (cached per
platform until `build-dawn.sh` or `spec/webgpu.h` changes), except on Linux
riscv64: Dawn is not cross-compiled for it yet, so that binary has `gui` (headless
windows) and `media`, without WebGPU. `wasmer -Vv` lists the guest APIs a binary
has.

`make build-wasmer` adds `napi-v8` when `ENABLE_NAPI_V8` is `1` or `true`, except
on Windows. Release builds set it on Linux x86-64, macOS and Windows (where the
`Makefile` ignores it). A binary with N-API runs Edge.js, a Node.js built on
N-API:

```bash
ENABLE_NAPI_V8=1 make build-wasmer
./target/release/wasmer run wasmer/edgejs -- --version
```

## C API

`lib/c-api-wasix` builds the shared library. It re-exports `wasmer-c-api` from
the engine and adds the `wasi_*` API on the WASIX v2 kernel; see
[sdk-and-cli.md](../architecture/sdk-and-cli.md).

```bash
make build-capi                        # all detected backends except LLVM
make build-capi-cranelift              # one backend: -singlepass, -cranelift, -llvm, -v8
make build-capi-headless               # headless build, into target/headless
make package-capi                      # collect library and headers into package/
```

The library is `target/release/libwasmer.so` (Linux), `libwasmer.dylib` (macOS)
or `wasmer.dll` (Windows). `make package-capi` lays out:

```text
package/
  include/   wasm.h, wasmer.h, wasmer_wasm.h
  lib/       libwasmer.{so,dylib,a} or wasmer.dll, wasmer.lib
```

`make build-capi` leaves LLVM out because it is not statically linked and breaks
the link. The C API test matrix also skips Singlepass, which lacks the multi-value
support the wasm-c-api tests need. Examples using the packaged library are in
[`lib/c-api-wasix/examples`](../../lib/c-api-wasix/examples).

## WLK workspace

The kernel crates live in `wlk/`, a sealed workspace excluded from the product
workspace. It has its own toolchain, lockfile, formatting, Clippy and CI
([ci.md](ci.md#wlk-workflow)); root `make lint` does not cover it. Product crates
use WLK crates through path dependencies, so no extra credentials or overrides are
needed. To build or check it, work inside `wlk/`:

```bash
cd wlk && cargo check --workspace --locked
```

From the product workspace, `cargo check --locked -p wasix-runtime -p wasix-exec
-p wasix-v1-adapter` checks the integration, and `make check-wasixv2-wasm` checks the
browser feature sets for `wasm32-unknown-unknown`. The layout is described in
[overview.md](../architecture/overview.md).

## Guest libc sysroots

The musl-based guest libc (libc2) is tracked as source in `guest/libc`. Building
its sysroots needs `wasixcc` with `wasm32-wasixv2` support on `PATH` and
`WASIXCC_LLVM_LOCATION` pointing at the wasix-org LLVM fork (branch
`wasix-22.1.8`). From the repository root:

```bash
make -C guest/libc wasixv2-sysroot wasixv2-sysroot-asyncify
export WASIXCC_SYSROOT_PREFIX=$PWD/guest/libc/build-wasixv2
```

This produces two sysroots under `guest/libc/build-wasixv2`: `sysroot-wasixv2`
(Wasm exception handling) and `sysroot-wasixv2-asyncify` (asyncify, used by
programs that fork). Building asyncify programs also needs binaryen's `wasm-opt`
(`WASIXCC_BINARYEN_LOCATION`). The builder's source and tool pins are in
`guest/libc/wasixv2/toolchain.env`. Using the sysroots for the guest suite is
covered in [wasix-suite.md](wasix-suite.md); regenerating libc's generated C
glue after an ABI change in [abi-changes.md](abi-changes.md).

Dynamically linked mains and side modules use a third sysroot with native
exceptions and position-independent code. Build it alongside the other two
with the same compiler wrappers that the Make targets use:

```bash
(
  cd guest/libc
  WASIXCC_TARGET=wasm32-wasixv2 WASIXCC_PURE=yes \
    CC=wasixcc AR=wasixar RANLIB=wasixranlib \
    wasixv2/build-sysroot.sh -o build-wasixv2 --config ehpic
)
```

This produces `sysroot-wasixv2-ehpic` under the same prefix. See the
[libc dynamic loading guide](../../guest/libc/wasixv2/README.md#native-ehpic-dynamic-loading-source-profile)
for the guest linker and TLS conventions.

## RISC-V

The `Makefile` builds for `riscv64` with Cranelift and LLVM; Singlepass does not
support RISC-V or LoongArch. The compiler backends themselves live in
wasmerio/wasmer-engine. CI cross-compiles the CLI and the C API for
`riscv64gc-unknown-linux-gnu` in a Docker image
([`.github/cross-linux-riscv64`](../../.github/cross-linux-riscv64)) with Cranelift
only, and release builds ship `wasmer-linux-riscv64.tar.gz`; the product tests do
not run on RISC-V. Backend-specific RISC-V limitations are tracked in
wasmerio/wasmer-engine.

## Packaging and installation

`make install`, `DESTDIR`, `WASMER_INSTALL_PREFIX` and the distribution archives
are covered in [packaging.md](packaging.md).
