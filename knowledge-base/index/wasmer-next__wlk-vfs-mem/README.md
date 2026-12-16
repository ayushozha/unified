# Crate Index: `wlk-vfs-mem` (`vendor/wasmer-next/wlk/crates/vfs-mem`)

- **Source tree:** `wasmer-next` · **Files:** `4` · **Lines:** `3412` · **Functions:** `198` (`27` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/data.rs` | 494 | 26 (10) | — | A regular file's contents: written blocks, and the ranges of blocks allocated to it. |
| `src/lib.rs` | 1365 | 98 (11) | `mmap-cow`, `locks`, `panics` | In-memory filesystem driver, the default writable root (tmpfs, after Linux's `mm/shmem.c` |
| `src/quota.rs` | 373 | 19 (6) | `locks`, `panics` | tmpfs's in-memory dquots (mm/shmem_quota.c), with fs/quota/dquot.c's limits, |
| `src/tests.rs` | 1180 | 55 (0) | `panics` | — |
