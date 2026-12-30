# Crate Index: `wasix-dylink` (`vendor/wasmer-next/lib/wasix/dylink`)

- **Source tree:** `wasmer-next` · **Files:** `14` · **Lines:** `12500` · **Functions:** `440` (`98` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/image.rs` | 33 | 2 (2) | — | What an image's sections say about how it links, read without validating or compiling it. |
| `src/lib.rs` | 33 | 0 (0) | — | Side-module metadata, link plans and loading for WASIX. |
| `src/metadata.rs` | 1076 | 34 (14) | `panics` | A fully typed core wasm import/export. Module-local type indices are not compared. |
| `src/plan.rs` | 564 | 13 (5) | `panics` | — |
| `src/runtime/cache.rs` | 497 | 22 (8) | `locks`, `panics` | Host-owned preparation, shared by opt-in native loader roots. |
| `src/runtime/closures.rs` | 886 | 19 (5) | `globals`, `asyncify`, `locks`, `panics` | Typed closure pools participate in the ordinary dynamic-image transaction. |
| `src/runtime/forward.rs` | 289 | 13 (6) | `tables`, `locks`, `panics` | Typed edges and unresolved-call traps, all using ordinary exec instrumentation. |
| `src/runtime/graph.rs` | 1360 | 46 (21) | `asyncify`, `panics` | A loader-owned direct-call slot, retained after its first concrete binding. |
| `src/runtime/load.rs` | 917 | 18 (11) | `locks`, `panics` | — |
| `src/runtime/mod.rs` | 4052 | 162 (4) | `globals`, `tables`, `dlopen`, `locks`, `panics` | Per-image EH/PIC loader. Shared state contains plans/source, never store-local functions. |
| `src/runtime/policy.rs` | 328 | 38 (4) | — | Guest ABI conventions, separate from graph publication and store ownership. |
| `src/runtime/startup.rs` | 1129 | 25 (2) | `locks`, `panics` | EH/PIC startup uses the existing graph, allocator and transaction before guest entry. |
| `src/store.rs` | 286 | 11 (9) | — | One store's instance of a side module, staged until every store has its own. |
| `src/tests.rs` | 1050 | 37 (7) | `unsafe`, `globals`, `tables`, `dlopen`, `asyncify`, `panics` | — |
