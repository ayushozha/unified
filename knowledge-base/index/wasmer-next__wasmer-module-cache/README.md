# Crate Index: `wasmer-module-cache` (`vendor/wasmer-next/lib/module-cache`)

- **Source tree:** `wasmer-next` · **Files:** `6` · **Lines:** `1013` · **Functions:** `70` (`13` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/filesystem.rs` | 203 | 13 (2) | `panics` | An [`ArtifactStore`] in a folder on the host filesystem, one file per artifact, which |
| `src/layered.rs` | 394 | 25 (3) | `unsafe`, `locks`, `panics` | When [`Layered::save`] writes a store. A store written in the background is a store whose |
| `src/lib.rs` | 40 | 0 (0) | — | Asynchronous caches for compiled modules, partitioned by engine and artifact format. |
| `src/memory.rs` | 106 | 10 (1) | `panics` | Compiled modules in memory: the first layer of a [`crate::Layered`] cache. |
| `src/progress.rs` | 114 | 6 (4) | — | Progress during module loading. |
| `src/types.rs` | 156 | 16 (3) | — | What a cache stores a compiled module under, alongside its engine's |
