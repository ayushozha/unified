# INF-04 · Move a complete offline WASIX image between hosts

A selected WASIX image can move between hosts in one deterministic archive with its transitive wheels and runtime fixtures. The receiving host supplies a compatible SDK and the trusted repository revision. This tar carries the image data only.

[Measured results](../../records/INF-04/02-experiment-and-benchmark.json). The two exports were byte-identical, the system tar reader listed every expected member, and a clean offline installation matched all 70 hashes. Restored math, analytics and command guests executed real operations.
