# SDK-02 · Public Rust API for native Wasmer worlds

Private main 81d8d915 has no wasmer-world crate. The existing package-first
SDK in vendor/wasmer-next/lib/sdk/native/src/lib.rs and plain.rs exposes
Wasmer, Sandbox and PlainInstance. The CLI and Python commands share that
stack, but it has no WorldSlot lifecycle. The benchmark in
benchmarks/omniworld/engine and vendor/wasmer-engine/lib/engine/tests/world_slot_multiplexer.rs
exercise the underlying native engine. Follow those and the engine's
examples/metering.rs for per-module fuel accounting. Reuse the engine from
the local workspace patch, preserving the native SDK and WLK dependency
boundary.

Add a sibling Rust SDK in vendor/wasmer-next/lib/sdk/world. Compile a plain
module once, allow a bounded memory and numeric exports, use the existing
WorldExecutor::checkpoint_slot and mount_slot on one mutex-protected
executor, and keep immutable opaque snapshots per branch. A dropped or
trapped call must not replace the last committed state. Bind snapshots to
their executor to reject foreign restores. Checkpointing cannot capture
arbitrary imports, passive segments or hidden tables, so reject unsupported
shapes rather than losing state. Leave WASIX commands to the existing
sandbox stack. Add fixtures matching the sibling native SDK tests and
exercise the public API from a separate crate, including wrong types,
memory growth, endless loops, concurrent branches and mismatched owners.

Compare new instances with reusing a saved image for identical guest
outputs. Report Darwin process footprint and RSS with checksums. No change
to the engine's layout, ABI or upstream package distribution. SDK-01 and
SDK-04 onward have their own acceptance criteria.

The first compile rejected moving a mutex containing StoreBox across workers.
That is the engine's intended thread-affinity contract. Follow its
world_slot_multiplexer test and share only the compiled module, engine and
immutable slots. Each thread caches at most one execution store, identified by
a weak program reference and replaced on program switches. Drop the cached
executor on the current thread when the program dies. No unsafe Send or Sync.
