# RT-01f · Resolve native imports without copying their names

## Scope and sources

The personal Unified repository has one main branch and no production branch. At `2cff8de2`, the import resolver and its allocation test file are identical to the base of the earlier local RT-01d commits `35766659` and `995af444`. No matching implementation appeared in the tracker, the project's PR history or the Linear searches for import resolution. This candidate reuses that work independently of any synchronous or asynchronous callback changes.

Paths are relative to `vendor/wasmer-engine`. The native `lib/engine/src/backend/sys/entities/instance.rs:40–43` resolves imports before instantiating the module. In `lib/engine/src/entities/imports.rs:55–74`, a successful `get_export` copies both name strings twice and performs two map probes. In `imports_for_module` at lines 140–156 each lookup copies both strings as well. The native iterator in `lib/types/src/module.rs:528–563` has already built owned import descriptions, including a function signature for each function import. The ordered `ModuleInfo.imports` map contains the names and distinct import indexes for duplicates. Finally `register_namespace` and `Extend` currently copy keys even when callers hand over their strings.

The [alpha 5 candidate](https://github.com/wasmerio/wasmer-engine/blob/073cda17/lib/engine/src/entities/imports.rs) stores Cow keys, moves names on registration and uses the pieces of an import description for lookup. Its module iterator still clones names and signatures. Its `import_functions` driver moves the formatted field name into `define`. Unified's `define` accepts short-lived string references. Keep that API and the concrete owned tuple item and iterator types used by existing callers. Report this driver difference when comparing times.

## Design and impact

Use the local RT-01d implementation of [HashMap borrowed lookup](https://doc.rust-lang.org/std/collections/struct.HashMap.html#method.get) to look up the two string slices as a tuple, preserving the same hash, names and field boundaries as the owned key. Native modules can skip signature construction when every name resolves. Keep the original typed error on missing imports and keep the iterator path for other backends. Follow the alpha 5 practice of moving existing owned strings through namespace registration and map extension. There is no change to the serialized module format, guest API, handle accounting or type checking at instantiation.

Tests have not run. Check duplicate and overwritten imports, empty strings, Unicode and namespace boundaries, allocation counts, the first missing signature and ownership of registered keys. Compare both process orders for the existing 10, 100 and 1,000 import drivers. Record any slower case, including non-native or missing-name paths where measured.
