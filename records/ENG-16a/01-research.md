# ENG-16a · Reuse a store after dropping fitted branches

## Evidence before the change

`origin/main` 81d8d91 and the current `benchmarks/omniworld/engine/src/py_vm.rs` hold late-bound extension functions in `DylinkWorldHandles::side_weak_cells`. Both `ThreadWorldPool::rewind_multi_instance` and the other rewind paths clear those cells for removed extensions. Dropping a complete world has no corresponding cleanup. A host function environment can also hold the same cell. The original ENG-16 test drops 160 plain interpreters with no fitted stack. It checks `Store::object_stats` after `Store::reclaim`.

The new nested test completed the first eight levels, then spent over a minute trying to construct its second tree. In a one-second sample of the test worker, all 162 captured stacks were under `StoreObjects::reclaim_unused` while creating globals. 144 were scanning live function tables. The VM source in `vendor/wasmer-engine/lib/vm/src/store.rs` correctly treats live table entries and external function handles as roots. I checked the original work, crate index, PRs, Linear and knowledge base. The observed pause needs a live-object count before drawing conclusions about its cause.

## Investigation and boundary

Run an isolated test with the real pinned extensions. Compare the parent store before a fork with the same store after dropping a mutated child. Count live instances, table elements, globals, memories and functions. Compare explicit unbinding with natural drop, and check the parent still calls its extensions. Reuse the existing rewind cleanup if the evidence supports it. Leave reference tracking, VM table traversal, generation checks and quota enforcement intact. Verify repeated cleanup, the last world, normal interpreter operation and recursive replay. Measure complete release and reuse in one store. Never treat a faster cleanup as correct unless the live counts and output agree.
