# Crate Index: `wasix-runtime` (`vendor/wasmer-next/lib/wasix/runtime`)

- **Source tree:** `wasmer-next` · **Files:** `12` · **Lines:** `8428` · **Functions:** `384` (`150` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/admitted.rs` | 521 | 29 (10) | `locks`, `panics` | Target-independent ownership of an admitted initial process. |
| `src/browser/relay.rs` | 239 | 15 (5) | `locks`, `panics` | Browser transport glue for B5's classic relay; Linux socket policy stays in vnet. |
| `src/browser.rs` | 195 | 11 (10) | `unsafe`, `locks`, `panics` | Shared-runtime browser assembly. JS bootstrap must finish before entering this API; |
| `src/directory.rs` | 359 | 9 (2) | `panics` | Byte-backed directory snapshots for embedders. All path, permission and mode |
| `src/embedding.rs` | 226 | 16 (10) | `panics` | External ownership of a process whose instances are supplied by an embedder. |
| `src/lib.rs` | 3810 | 181 (69) | `mmap-cow`, `locks`, `panics` | Embedding facade: assembles the kernel, filesystem drivers, network backends, layers and the |
| `src/own_thread.rs` | 213 | 12 (3) | `locks`, `panics` | A process's first image on a host thread of its own. |
| `src/package/import.rs` | 444 | 15 (6) | `locks`, `panics` | Machine-lifetime imports into existing package overlays. |
| `src/package/resolved.rs` | 950 | 32 (10) | `locks`, `panics` | Resolved package representation and the shared installation plan. |
| `src/package/wasmer_command.rs` | 425 | 22 (4) | — | The opt-in guest `wasmer run` command and its embedder-supplied resolver. |
| `src/package.rs` | 953 | 36 (17) | `locks`, `panics` | Byte-backed package assembly. Acquisition, credentials and persistent caches belong |
| `src/terminal.rs` | 93 | 6 (4) | `locks` | Native host-terminal policy for a machine's Console. |
