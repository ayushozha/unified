# mem-006: Memory Telemetry & Darwin Background Compression Rule

- **Rule:** Always record both `ri_phys_footprint` and `ri_resident_size` (`RSS`) via `proc_pid_rusage(RUSAGE_INFO_V2)`.
- **Trap:** Never run a multi-GB allocation/teardown test inside the *same* OS process immediately before measuring fine-grained KB/world CoW deltas—Darwin's asynchronous memory compressor reclaims earlier freed heap pages mid-run, artificially lowering `phys_footprint` deltas. Run density ladders in a clean process baseline.
