# INT-02j · Reuse table analysis for one immutable executable

## Baseline

At `ayushozha/unified` main `2cff8de2`, no production or integration branch exists. The local source search, project memory, GitHub reviews for #2, #3 and #5, and a Linear search found no existing main-image proof cache. The separate INT-02i experiment shares one native SDK client between Python checkouts. Neither change requires the other.

Under `vendor/wasmer-next`, `lib/wasix/exec/src/process.rs::run_next` loads the executable and `lib/sdk/native/src/wasix/compiler.rs::NativeLoader::load` validates the module on every launch. Even after a module-cache hit, `lib/wasix/exec/src/abi.rs::Abis::with_image_source` calls `lib/wasix/exec/src/table_analysis.rs::TableAnalysis::scan` on the original bytes. It walks every function to detect changes to indirect calls. In one 10-second macOS sample of repeated Python commands, 898 of 5,538 samples inside `run_next` included `with_image_source`. The separate dynamic-library path accounted for 2,352 other samples. These are stack samples, not measured latency savings.

## Decision and boundaries

Follow `wlk/crates/syscalls/src/control.rs::Image::identity` and the weak byte ownership in `lib/wasix/dylink/src/runtime/cache.rs::SourceKey::of`. Keep one slot in the SDK's existing `CompilationOwner`. It requires the same live immutable byte owner, byte address and length, unique engine ID and process-local module ID. The entry holds a weak reference and a once-initialized pair of booleans. No package hash, path or guest claim can supply a proof. A single miss replaces the slot. Concurrent launches of the same image can share the scan, and the lock is released before reading the module.

Retain default behavior for loaders without an opt-in cache, copied bytes and poisoned locks. Each successful load still binds the raw analysis through `Abis::with_image_analysis`, so each set of instantiation hooks can independently suppress it. Keep command-specific engine owners separate. Do not touch executable validation, virtual commands, side libraries, stores, instance data, table contents or the guest ABI. Caching a mutable process, trusting a declared digest or omitting the scan for a particular guest would break these boundaries.

## Planned checks

Cover exact reuse, equal bytes in different owners, fresh engine and module IDs, copied bytes, shared recorded hashes with different bytes, table writers, malformed input, concurrent callers, owner release and hook conservatism. Compare isolated releases in opposite orders, including cold and warm latency and both Darwin memory counters. Recheck existing loader and Python isolation tests.
