# RT-01d · Resolve existing imports using borrowed names

## Baseline

Personal main 81d8d915 and the pinned Wasmer Engine 8 alpha 4 both build owned names on each lookup. In vendor/wasmer-engine/lib/engine/src/entities/imports.rs, Imports::get_export does a contains check and a second lookup. Each allocates two strings. Imports::imports_for_module also constructs every import type, then duplicates the two names again. In lib/types/src/module.rs, ModuleInfo already holds the ordered ImportKey records, including duplicate names with distinct import indexes. The native backend uses that exact order. Module::sys_artifact returns None for other backends. V8 does not implement Module::info.

There is no production branch on this personal repository. Searches of existing records, knowledge-base, open and closed PRs for imports_for_module and import resolution, and the returned Linear matches found no existing change for this lookup. The other latency work covers environments, lifetimes and polling. The first repaired run of the alpha 4 import_functions benchmark was inconclusive at all three sizes. Unified took 5.02 µs for 10 functions, 45.68 µs for 100 and 475.61 µs for 1,000. This change targets per-instance work and keeps all ownership checks.

## Scope and failure modes

Read names from the native module, with the standard [borrowed-key lookup](https://doc.rust-lang.org/std/collections/struct.HashMap.html#method.get). Keep the map and its public iterator types. The borrowed hash and equality must be identical to the owned tuple even when names contain separators, Unicode or empty strings. Do not deduplicate, reorder or collapse namespaces. Preserve the original typed LinkError on a miss, store checks, the non-native path, and the owned handles returned to callers. Reuse the thread-local counting allocator in tests/async_allocations.rs. Check duplicate and missing imports, skips, overrides and allocations, run the release suite, then compare the original upstream drivers in both orders. No changes to user workloads or time limits.
