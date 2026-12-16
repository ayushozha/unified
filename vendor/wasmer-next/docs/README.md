# Developer documentation

Documentation for working on this repository. User-facing documentation for
Wasmer lives at [docs.wasmer.io](https://docs.wasmer.io/); it describes released
versions and may lag this repository. When a document here disagrees with the
code, the `Makefile` or `--help` output, the code wins.

Start with [CONTRIBUTING.md](CONTRIBUTING.md), then
[architecture/overview.md](architecture/overview.md) and
[workflows/build.md](workflows/build.md).

## Project policy

| Document | Covers |
| --- | --- |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Issues, pull requests, commit titles, lint gates, code style |
| [SECURITY.md](SECURITY.md) | Supported versions and how to report a vulnerability |

## Architecture

How the system is structured and why.

| Document | Covers |
| --- | --- |
| [overview.md](architecture/overview.md) | Repository and crate map, layering, dependency rules, the sealed WLK workspace, submodules |
| [kernel.md](architecture/kernel.md) | The WLK kernel: processes, signals, credentials, namespaces, memory, IPC, terminals, polling, cgroups, core dumps |
| [abi-and-codegen.md](architecture/abi-and-codegen.md) | The guest ABI, the `Syscalls` trait and layers, the canonical WIT and what is generated from it |
| [filesystems.md](architecture/filesystems.md) | The VFS and its drivers: memory, host directories, overlay, packages, browser, FUSE |
| [networking.md](architecture/networking.md) | Socket-level networking, port tables, publishing, DNS, host, switch and browser backends |
| [host.md](architecture/host.md) | The `Host` and `Executor` traits the kernel runs on: clocks, timers, entropy, shared memory, threads; tokio and browser hosts |
| [execution.md](architecture/execution.md) | Loading and running Wasm: module loader, instances, suspension, signals, interruption, asyncify, fork, function tables, dynamic linking |
| [wasix1-adapter.md](architecture/wasix1-adapter.md) | How WASIX v1 and WASI preview1 programs run on the v2 kernel |
| [compatibility.md](architecture/compatibility.md) | Linux compatibility goals, where Wasm limits them, unsupported interfaces, platform gaps |
| [sdk-and-cli.md](architecture/sdk-and-cli.md) | The native SDK, how `wasmer run` is built on it, C API, Swift, Python and JS bindings |
| [extensions.md](architecture/extensions.md) | Instance extensions and the runner: N-API, the wasm C API, GUI, WebGPU, media |
| [engine.md](architecture/engine.md) | The external wasmer-engine dependency and how product code uses it |
| [browser.md](architecture/browser.md) | Running WASIX v2 in a browser: workers, JSPI, deployment contract |
| [native-runner.md](architecture/native-runner.md) | `wlk-native`, the experimental runner for native Linux ELF programs |

## Workflows

How to do things.

| Document | Covers |
| --- | --- |
| [build.md](workflows/build.md) | Toolchains, submodules, compiler backends, optional host APIs, C API, guest libc sysroots |
| [testing.md](workflows/testing.md) | Every test suite and how to run it |
| [wasix-suite.md](workflows/wasix-suite.md) | The `tests/wasix` guest suite: setup, filters, expected failures, blessing |
| [abi-changes.md](workflows/abi-changes.md) | Changing the WASIX v2 ABI and regenerating kernel, exec and libc code |
| [browser-testing.md](workflows/browser-testing.md) | Building the browser runtime and running the browser suites |
| [engine-development.md](workflows/engine-development.md) | Fetching, updating and patching the engine dependency |
| [debugging.md](workflows/debugging.md) | Logging, syscall tracing, C reproductions, performance measurement, profiling |
| [ci.md](workflows/ci.md) | CI workflows, change-based job selection, labels, advisories policy |
| [release.md](workflows/release.md) | The release process |
| [packaging.md](workflows/packaging.md) | Notes for OS distribution packagers |

## Elsewhere in the tree

Crates and test suites with enough detail of their own keep it next to the
code, for example [`wlk/README.md`](../wlk/README.md),
[`lib/wasix/dylink/README.md`](../lib/wasix/dylink/README.md),
[`lib/wasix/codegen/README.md`](../lib/wasix/codegen/README.md),
[`lib/sdk/native/README.md`](../lib/sdk/native/README.md),
[`wlk/crates/native/README.md`](../wlk/crates/native/README.md) and
[`tests/wasix/README.md`](../tests/wasix/README.md).
