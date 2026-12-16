# SDK-01 · Installable Python package for shared Wasmer worlds

On private main 81d8d915, vendor/wasmer-next/lib/sdk/python/pyproject.toml
distributes wasmer-sdk via UniFFI and the package-first native SDK. It does
not provide the wasmer-rl environment or world checkpoints. SDK-02 now
provides Program, World::call and Snapshot::memory in lib/sdk/world. Use
them directly instead of implementing another VM. Expose the original
function signature for Python's checked numeric conversions. Build the
separate wasmer-rl wheel with [Maturin's mixed package layout](https://www.maturin.rs/project_layout.html)
and [PyO3](https://docs.rs/pyo3/0.30.1/pyo3/). Those are the requested
native bridge and its standard packaging tool. No new runtime service or
change to the existing Python module is needed.

Use [CPython's buffer API](https://docs.python.org/3/c-api/buffer.html#c.PyBuffer_FillInfo)
to pin the immutable Rust checkpoint as the read-only exporter. Match
PyO3's tests/test_buffer_protocol.rs and detach the interpreter during
compilation and guest execution. Use the stable Python 3.11+ ABI because
the buffer structure is available there. Keep code and memory in the host
process. Do not expose guest address integers or writable working memory.
Check actual pip installation into clean environments, garbage collection
with a live view, mutation, failures, foreign checkpoints, numeric limits
and GIL release. Compare view acquisition and an explicit copy for the
same memory, recording process memory, latency and content hashes.
