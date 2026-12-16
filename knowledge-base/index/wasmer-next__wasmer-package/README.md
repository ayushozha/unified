# Crate Index: `wasmer-package` (`vendor/wasmer-next/lib/package`)

- **Source tree:** `wasmer-next` · **Files:** `30` · **Lines:** `16367` · **Functions:** `642` (`158` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/commands.rs` | 357 | 17 (11) | `panics` | Resolved package-command bytes and their manifest metadata. |
| `src/convert/error.rs` | 48 | 4 (2) | — | — |
| `src/convert/mod.rs` | 5 | 0 (0) | — | — |
| `src/convert/webc_to_package.rs` | 638 | 15 (1) | `tables`, `panics` | Split a volume name or host path from an untrusted container into |
| `src/error.rs` | 144 | 1 (0) | — | Errors that may occur while loading a Wasmer package. |
| `src/http/reqwest.rs` | 421 | 14 (2) | `locks`, `panics` | The client of streamed requests, made at the first one and kept, so that requests |
| `src/http.rs` | 533 | 33 (9) | `locks`, `panics` | HTTP request/response contracts for package acquisition and embedder providers. |
| `src/lib.rs` | 26 | 0 (0) | — | — |
| `src/loader.rs` | 2098 | 92 (25) | `mmap-cow`, `locks`, `panics` | Package-container acquisition and persistent checkout caches. |
| `src/macros.rs` | 130 | 13 (0) | `panics` | Macros and abstractions used during testing. |
| `src/package/manifest.rs` | 1416 | 56 (2) | `mmap-cow`, `panics` | — |
| `src/package/mod.rs` | 298 | 3 (0) | `panics` | Load a Wasmer package from disk. |
| `src/package/package.rs` | 2027 | 68 (23) | `unsafe`, `panics` | — |
| `src/package/strictness.rs` | 49 | 3 (3) | `panics` | The strictness to use when working with a |
| `src/package/volume/fs.rs` | 692 | 23 (9) | `mmap-cow`, `panics` | A lazily loaded volume in a Wasmer package. |
| `src/package/volume/in_memory.rs` | 469 | 21 (2) | `panics` | An in-memory representation of a volume. |
| `src/package/volume/mod.rs` | 40 | 4 (0) | — | An abstraction over concrete volumes implementation to be used in a Wasmer Package. |
| `src/resolver/backend_source.rs` | 1601 | 45 (6) | `locks`, `panics` | A [`Source`] which will resolve dependencies by pinging a Wasmer-like GraphQL |
| `src/resolver/filesystem_source.rs` | 70 | 2 (0) | — | A [`Source`] that knows how to query files on the filesystem. |
| `src/resolver/in_memory_source.rs` | 328 | 11 (7) | `panics` | A [`Source`] that tracks packages in memory. |
| `src/resolver/inputs.rs` | 365 | 19 (15) | `panics` | A dependency constraint. |
| `src/resolver/local_registry_source.rs` | 498 | 25 (1) | `panics` | A [`Source`] backed by a directory tree laid out like a registry: |
| `src/resolver/mod.rs` | 59 | 2 (2) | — | — |
| `src/resolver/multi_source.rs` | 252 | 12 (4) | `panics` | A [`Source`] that works by querying multiple [`Source`]s in succession. |
| `src/resolver/outputs.rs` | 206 | 12 (8) | — | The item's original name. |
| `src/resolver/resolve.rs` | 2382 | 84 (4) | `panics` | — |
| `src/resolver/source.rs` | 154 | 7 (2) | — | Something that packages can be downloaded from. |
| `src/resolver/utils.rs` | 195 | 13 (6) | `panics` | Compare two versions so that, among versions of equal SemVer precedence, a |
| `src/resolver/web_source.rs` | 600 | 32 (9) | `locks`, `panics` | A [`Source`] which can query arbitrary packages on the internet. |
| `src/utils.rs` | 266 | 11 (5) | — | Check if something looks like a `*.tar.gz` file. |
