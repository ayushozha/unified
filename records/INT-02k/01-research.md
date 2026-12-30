# INT-02k · Reuse validated dynamic-library preparation within one SDK client

## Baseline and evidence

At `ayushozha/unified` main `2cff8de2`, there is no production or integration branch. Open and merged PR searches for dylink, forwarders and WASIX, project notes, sibling branches and Linear showed related checkpoint and compilation work. The current native SDK still leaves the existing machine cache disconnected.

Under `vendor/wasmer-next`, `lib/sdk/native/src/wasix/compiler.rs::ClientState` owns compiled modules and engines. In `lib/sdk/native/src/wasix/mod.rs`, each command creates a machine without a shared `MachineBuilder::dylink_cache`. The v1 adapter consequently prepares the libraries again. `lib/wasix/dylink/src/runtime/cache.rs::DylinkCache` already accounts for retained bytes, handles concurrent requests, tracks shared image owners and evicts the least recently used entries.

In the shared Python pool, 2,352 of 5,538 guest launch samples were in side-library preparation. An isolated trace of a 32 MiB budget counted 20 misses, 17 evictions and no hits. One main and three library charges totaled 52,518,358 bytes. The 64 MiB combined diagnostic later retained those entries and two validated forwarding modules. The two changes need separate evidence and rollback.

## Decision and risks

Attach one 64 MiB cache per native SDK client following `lib/wasix/runtime/src/lib.rs::dylink_cache_reuses_preparation_across_machines_and_isolates_engines`. Keep the existing loader and all policy checks. Commands with custom engine settings stay on their existing local path. Other targets remain unchanged. The budget uses the existing conservative charges and allocates on demand.

A wrong hit could bind another module or leak guest state. Cache only immutable preparation. Every command creates its own store, imports, instance, memory, globals and function table. Test reuse across fresh sandboxes, changed library content, client separation and command-specific engines. Measure warm and cold checks, the physical footprint and RSS. Exclude the separate forwarding change from this feature.
