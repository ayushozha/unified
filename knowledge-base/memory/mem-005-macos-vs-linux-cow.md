# mem-005: Hardware Copy-on-Write Split (macOS `mach_vm_remap` vs Linux `memfd` + `UFFDIO_WP`)

- **macOS `arm64` (`16 KiB` pages):** `mach_vm_remap(mach_task_self_, ..., VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, ..., copy=1)` snapshots a `22 MiB` live Python+SQLite heap in `~85 µs` and rewinds in **`31.6 µs` median** (`0` physical bytes copied up front).
- **Linux `x86_64`/`arm64` (`4 KiB` pages):** `vendor/wasmer-next/lib/wasix/exec/src/base.rs` freezes initial memory into a sealed `memfd` (`MAP_PRIVATE`), while `CHK-11`/`CHK-12` must add `UFFDIO_WP` or soft-dirty `pagemap` tracking to restore only modified pages in `<30 µs` on production Linux GPU nodes.
