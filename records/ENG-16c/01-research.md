# ENG-16c · Repeated guest function lookups

## Scope

Main 81d8d915 has no separate production or integration branch in this fork. The repair for table writes in ENG-16b is local. This is a separate path. None of the personal pull requests, work records or tests cover the cost of repeatedly reading one guest callback while its instance stays alive.

The native backend's Function::from_vm_funcref inserts a new VMFunction for each conversion. StoreObjects::bind_inserted_function_owner appends the handle to the guest instance. It can only be freed with that owner. In contrast, VMInstance::lookup_by_declaration caches a single handle per exported local function.

[Wasmer issue 6851](https://github.com/wasmerio/wasmer/issues/6851) and [NAPI PR 51](https://github.com/wasmerio/napi/pull/51) track a related problem. The NAPI change caches callbacks at the adapter and its review asks for a fix in the engine. RUN-1081 is complete upstream. This fork can use the engine's existing instance map to handle tables, globals and ref.func results together.

## Acceptance

Reproduce growth first on the existing runtime. Require capacity bounded by the number of distinct functions with the owner still alive, correct guest results and no objects left after the final handle drops. Exercise exported and private functions, surviving references, import offsets, multiple instances, slot reuse and host callbacks. Keep instance ownership, escape tracking and generation checks. No process-wide pointer cache and no changes to benchmark workloads.
