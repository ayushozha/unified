# RT-01e · Borrow the registered environment during a synchronous callback

## Baseline and evidence

The December 29 baseline is `ayushozha/unified` at `2cff8de2`. Unified has no production branch. [PR 5](https://github.com/ayushozha/unified/pull/5) introduced generation checks and reference tracking so the store can reclaim unused slots. No open PR covers this change. Linear RUN-1152 discusses the cost of moving between the host and guest in the upstream engine. This experiment targets the extra ownership operations in Unified only.

The earlier local commits `6566b789` and `40aff155` already include tests and a scoped borrow. The target files at their base `e7ee6615` match the current main branch. Reapply only those changes here. The earlier single-order measurements in `borrow-r1-{vendor,eg,engine}.csv` showed 10.87 ns for a typed callback with host state, 7.74 ns with a borrowed handle and 6.90 ns on Wasmer Engine 8 alpha 4. These figures motivate the experiment. They do not measure this build.

## Code and design

Paths below are relative to `vendor/wasmer-engine/lib`.

- `vm/src/store.rs:2873–2906`, `StoreHandle::clone` and `Drop`, update both the live handle count and an Arc counter.
- `engine/src/backend/sys/entities/function/mod.rs:94–113` and `:1572–1598`, `new_with_env` and the typed callback wrapper, already have an owner that lives for the entire synchronous call. Each currently clones that owner's handle.
- `engine/src/backend/sys/entities/function/env.rs:40–45,119–167` defines the difference between a consumed handle and a temporary view. Reborrowing also currently copies a handle.
- `engine/src/entities/function/env/inner.rs:98–116`, `on_store`, can hand a view to the asynchronous path. Preserve the separate owned handle there.

Use the earlier [standard Cow pattern](https://doc.rust-lang.org/std/borrow/enum.Cow.html) to borrow for the duration of the synchronous call and shorter reborrows. A handle obtained through `as_ref` must hold its own lease. Keep ownership after `into_mut` and on asynchronous handoff. Leave the store, generation checks, host stack switch, type checks, guest ABI and non-native backends unchanged. An untracked copy would let a handle outlive its owner. A raw pointer would lose the compiler's lifetime checks.

## Verification plan

Tests have not run yet. Check typed and dynamic callbacks, reborrows, handles escaping the callback, reclamation after drop, replacement with a different type, async calls and trapped invocations. Compare matching release builds in both process orders, including guest callbacks without host state as controls. Check both client-visible outputs and timing. Report any tradeoff on paths that still require ownership.
