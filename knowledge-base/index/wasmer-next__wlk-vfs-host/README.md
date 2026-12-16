# Crate Index: `wlk-vfs-host` (`vendor/wasmer-next/wlk/crates/vfs-host`)

- **Source tree:** `wasmer-next` · **Files:** `3` · **Lines:** `3087` · **Functions:** `162` (`3` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 97 | 2 (1) | — | Filesystem driver that passes through to a host directory. |
| `src/linux.rs` | 1566 | 81 (1) | `unsafe`, `locks`, `panics` | The Linux implementation: `O_PATH` descriptors and `*at` calls. |
| `src/macos.rs` | 1424 | 79 (1) | `unsafe`, `locks`, `panics` | macOS vnode descriptors; no path string authorizes access to an existing node. |
