# mem-002: Internal Non-Exported Mutable Wasm Globals (`mimalloc` TLS Pointers)

- **Fact:** Stock `python313.wasm` (`18,086,812` bytes, CPython `3.13.15` + SQLite `3.53.3`) contains internal mutable Wasm globals (`#24` and `#215`) holding `mimalloc`'s `_mi_heap_default` thread-local heap pointers that are **not** listed in the Wasm Export Section.
- **Consequence:** In-place `rewind()` on the *same* `Instance` works only if those globals were not shifted, whereas cross-instance `fork` onto a fresh `Instance` traps immediately inside `PyObject_Malloc` unless **all mutable globals** (imported + internal local `VMGlobalDefinition`s) are snapshotted and restored via `wasmer-vm` / `wasmer-engine`.
