# mem-003: Three Engine Ceilings Between 78 and 1,000,000 Concurrent Worlds

1. **`78` CPython instances per `Store`:** Caused by `Tunables::max_table_elements()` defaulting to `1,000,000` (`78 * 12,816 = 999,648`). Override `max_table_elements()` or shard `Store`s (`ENG-16`).
2. **`16,320` instances per `arm64` process:** Caused by default `MemoryStyle::Static` reserving `8 GiB` virtual space per instance out of `128 TiB`. Bounded modules (`<= 64 MiB`) must use `MemoryStyle::Dynamic` (`ENG-01`).
3. **`~3.1 MB` RSS per eager CPython `Instance`:** Caused by duplicating `26,000`-function `VMCallerCheckedAnyfunc` and `12,816`-slot `VMTable` vectors per `Instance`. Multiplexing CoW world state onto `N_cores` warm executor `Instance`s drops standby cost to `~0.6–7.9 KB/world` (`ENG-15`).
