# Changelog

*The format is based on [Keep a Changelog].*

[Keep a Changelog]: http://keepachangelog.com/en/1.0.0/

Changes before wasmer-next are recorded in the
[wasmerio/wasmer](https://github.com/wasmerio/wasmer/blob/main/CHANGELOG.md)
repository.

## **Unreleased**

## 8.0.0-alpha.1 - 10/12/2026

First release from wasmerio/wasmer-next, a preview of Wasmer 8. WASIX is now
built on the Wasmer Lightweight Kernel (WLK 0.0.1, the `wlk-*` crates): a
Linux-compatible kernel for Wasm guests with its own VFS and socket-level
networking. WASIX v2 guests call it through the typed `wasixv2` ABI, and WASIX v1
and WASI preview1 guests run unchanged through the v1 adapter (`wasix-v1-adapter`).
The engine (compilers, VM, the `wasmer` Rust API) lives in wasmerio/wasmer-engine
and is used at 8.0.0-alpha.1. The CLI, `libwasmer`, the native SDK
(`wasmer-sdk`), N-API and Swift embeddings sit on top. The release binaries
include the experimental GUI, WebGPU and media guest APIs (`wasmer-gui`,
`wasmer-webgpu`, `wasmer-media`). Crates still on 0.x use the derived version
0.800.0-alpha.1. APIs and the WASIX v2 ABI may change before 8.0.0.

