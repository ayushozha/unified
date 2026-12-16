# CI-02 · Grow live Darwin shared files and account for written pages

XNU permits one ftruncate on a POSIX shared object. Even zero consumes that opportunity. Reserve the wasm32 range sparsely and keep length separate. Preserve all live mappings and their high-water mark. mincore reports resident pages while fstat returns zero blocks. Include paged-out pages when clearing a sparse range.

A file's quota and stat block count use guest allocation ranges. Hardware pages can be larger, and zeroing does not guarantee reclamation. The [readback measurement](../../records/CI-02/02-experiment-and-benchmark.json) tracks object residency separately from the embedding process.
