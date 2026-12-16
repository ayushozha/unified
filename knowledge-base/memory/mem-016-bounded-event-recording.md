# DET-05 · Bounded syscall and trajectory exports

Create one `wlk_record::Recorder` per machine. Its layer records scalar arguments, returns and cancellations. Pass allowed application bytes through `step`. A call entry has an event index. Use that index to pair the completion even when a later task finishes first. Export reports pending calls or quota exhaustion. It never silently drops the tail.

Linux syscall numbers omit WASIX extensions. Three extensions supply a seventh argument outside `Syscall::args`. Keep their operation tags and extra values distinct. Decode requires explicit maximum byte and event counts. The format uses the workspace bincode codec and a SHA-256 corruption check. Keep recordings private.

The [pipe measurement](../../records/DET-05/02-experiment-and-benchmark.json) produced five identical 1,061,585-byte exports with 81,925 events each. Recording cost 375 ns per step at the median in this workload. Full heap capture and arbitrary syscall replay are outside this interface.
