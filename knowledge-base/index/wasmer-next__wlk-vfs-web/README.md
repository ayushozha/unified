# Crate Index: `wlk-vfs-web` (`vendor/wasmer-next/wlk/crates/vfs-web`)

- **Source tree:** `wasmer-next` · **Files:** `4` · **Lines:** `2079` · **Functions:** `108` (`9` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 634 | 53 (3) | `locks`, `panics` | Browser directory providers behind the existing VFS traits. |
| `src/local.rs` | 449 | 20 (4) | `locks`, `panics` | Native-testable provider using existing drivers, also usable in a browser runtime heap. |
| `src/protocol.rs` | 177 | 5 (2) | — | Owned records for a browser directory provider. These are host records, not a guest ABI. |
| `src/tests.rs` | 819 | 30 (0) | `locks`, `panics` | — |
