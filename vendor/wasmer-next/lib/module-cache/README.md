# `wasmer-module-cache`

Asynchronous caches for compiled WebAssembly modules, used by the Wasmer CLI,
SDKs and WASIX module loader.

A `ModuleCache` is usually a `Layered` stack: an in-memory layer in front of
`ArtifactStore`s such as `FileSystemCache` (feature `filesystem`), the versioned
on-disk layout package execution uses. Keys (`CacheKey`) partition entries by
module hash, engine and artifact format.

For the engine's synchronous `Cache` trait, `FileSystemCache` and Blake3 `Hash`,
use the [`wasmer-cache`](https://crates.io/crates/wasmer-cache) crate from
wasmerio/wasmer-engine.
