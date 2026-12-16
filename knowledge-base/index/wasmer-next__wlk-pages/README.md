# Crate Index: `wlk-pages` (`vendor/wasmer-next/wlk/crates/pages`)

- **Source tree:** `wasmer-next` · **Files:** `3` · **Lines:** `1160` · **Functions:** `93` (`7` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 350 | 36 (2) | `mmap-cow`, `locks`, `panics` | Shared pages: host memory that the linear memories of several processes map at once, as |
| `src/map.rs` | 358 | 26 (4) | `unsafe`, `mmap-cow`, `panics` | Placing an object's pages inside a host mapping, such as a linear memory's reservation, and |
| `src/memfd.rs` | 452 | 31 (1) | `unsafe`, `mmap-cow`, `locks`, `panics` | The host's anonymous shared memory file: `memfd_create` on Linux (`mm/memfd.c`, a file on |
