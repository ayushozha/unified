# Distribution packaging

Notes for packaging Wasmer in an OS distribution. Build mechanics are in
[build.md](build.md); this page covers what a packager needs on top.

## Sources

Build from a checkout with the product submodules at their pinned revisions,
or from the release archive `wasmer-full-source.tar.gz`, which contains every
submodule: N-API, GUI, WebGPU, media and the test fixtures. Cargo needs the GUI,
WebGPU and media manifests even for builds with those features disabled. For a
checkout, follow the [checkout instructions](build.md#getting-the-sources) before
vendoring.

For offline builds, run `cargo vendor` in the complete checkout, configure
Cargo with the source replacement it prints, and build with the locked
dependencies. These include the engine Git revision in `Cargo.lock`.

## Building

The default Make target builds the CLI, the C API and the headless C API.
See [compiler backends](build.md#compiler-backends) for detection and build
options.

For reproducible builds, set `WASMER_REPRODUCIBLE_BUILD=1`. This omits the build
timestamp (`commit-date:`) from `wasmer --version -v`.

## Installing

`make install` installs into `DESTDIR`, which defaults to `/usr/local` and is used
as the complete install prefix; there is no separate `prefix` variable. Set
`WASMER_INSTALL_PREFIX` at build time to the final prefix: the CLI compiles it in
as its fallback `WASMER_DIR`, and `make install` generates `wasmer.pc` from
`wasmer config --pkg-config`, skipping it with a warning when the variable was not
set. `DESTDIR` must therefore include the prefix:

```bash
export WASMER_INSTALL_PREFIX=/usr
make
DESTDIR=/tmp/staging/usr make install
```

| Target | Installs |
| --- | --- |
| `install-wasmer` | `bin/wasmer` |
| `install-capi-headers` | `include/wasmer.h`, `wasmer_wasm.h`, `wasm.h`, `wasm.hh`, `wasmer-README.md` |
| `install-capi-lib` | `lib/libwasmer.so.<version>` with `.so.<major.minor>`, `.so.<major>` and `.so` symlinks (Linux only) |
| `install-pkgconfig` | `lib/pkgconfig/wasmer.pc`, from the built CLI |
| `install-misc` | `share/licenses/wasmer/LICENSE` |

`make install` runs all of these. `make install-capi` installs only the C API and
writes `wasmer.pc` itself (with `DESTDIR` as its prefix), without needing the CLI.

## Splitting into subpackages

A split package can look like this:

| Package | Contents |
| --- | --- |
| `wasmer` | the CLI |
| `wasmer-headless` | `wasmer-headless`, a stripped, size-optimized subset of the CLI with logging compiled out and Singlepass as its only compiler; only worth shipping in a split |
| `libwasmer` | `libwasmer.so*` |
| `libwasmer-dev` | headers and `wasmer.pc` |
| `libwasmer-static` | `libwasmer.a` |

Build the headless CLI explicitly:

```bash
make build-wasmer-headless-minimal
```

It is built for the host triple, at `target/<host-triple>/release/wasmer-headless`,
while `make install-wasmer-headless-minimal` installs from
`target/release/wasmer-headless`; copy the binary there first or install it
directly.

## binfmt_misc

`wasmer binfmt` registers Wasmer as the binfmt_misc interpreter for Wasm binaries.
[`scripts/wasmer-binfmt.service.example`](../../scripts/wasmer-binfmt.service.example)
is an example systemd unit that registers it at boot. Consider linking the
`wasmer` binary statically, so the interpreter also works inside mount namespaces
where the host's libraries are not visible.
