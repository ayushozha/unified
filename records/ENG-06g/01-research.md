# ENG-06g · Size a compilation pool by work at each stage

## Starting point

This trial starts at ENG-06e `9a417ddb` and excludes ENG-06f. Private main and origin/main are `2cff8de2`, with no separate production branch. I checked the personal PR list, [PR 4](https://github.com/ayushozha/unified/pull/4), [PR 6](https://github.com/ayushozha/unified/pull/6), Linear [RUN-649](https://linear.app/wasmer/issue/RUN-649) and [EDGE-1267](https://linear.app/wasmer/issue/EDGE-1267), the core engine chapter, memory card 523 and the local compiler branches. ENG-06a shares workers. ENG-06b changes how bodies are packed. Neither policy is included here.

[ENG-06e](../ENG-06e/03-blast-radius.md) reduced the six-label median from 910.01 to 204.48 µs. The separate worker sweep still found a gap when many short bodies fit a single job. With 16 short functions, one thread took 428 µs and the combined parent default took 1,263 µs. With 1,024 functions the parent took 17.94 ms at one worker and 17.00 ms at four. The sweep used one signature per module and reused the engine. Test other shapes before drawing conclusions.

## Existing behavior

- In `vendor/wasmer-engine/lib/compiler-cranelift/src/compiler.rs`, `compile_module_internal` creates a fresh private pool. Main and alpha 5 choose the configured thread limit. ENG-06e caps it by local bodies plus imported functions plus signatures. Body translation, signature trampolines, import trampolines and linking run in sequence. This parent still schedules the two trampoline groups outside the private pool.
- `lib/compiler/src/compiler.rs` builds body buckets from actual byte lengths. Cranelift passes `WASM_LARGE_FUNCTION_THRESHOLD / 3`. One translation worker can process a whole bucket. Counting individual functions overestimates parallel work when many bodies fit together. `emit_metadata_and_link` passes one file per local body, import trampoline and signature trampoline, plus a metadata object, to the linker. Export aliases add no object.
- Pinned libwild 0.11.0 `src/input_data.rs:1055` reserves eight low bits per file index. `src/grouping.rs:124–186,276–284` uses the corresponding private `MAX_FILES_PER_GROUP` as its default group size. Symbol counts and `WILD_FILES_PER_GROUP` can split earlier. This is an estimate of linker concurrency, independent of a fixture size.

## Design and limits

Reuse the same sorted body buckets and drop them after translation. Limit workers to the largest of the body bucket count, signature count, import count and estimated linker groups, always within the configured bound. Include metadata so an empty module has a worker. Retain saturating arithmetic. Source-level debug maps can temporarily coexist with the bucket list and may use different job sizes. Check memory and timing on larger modules.

Keep public APIs, validation, callbacks, cancellation, metering, traps and object order unchanged. Test empty and nonempty cases, aliases, import-only and signature-heavy modules, bucket and linker boundaries, progress, cancellation and the configured cap. Compare independent body sizes, signatures and imports against the measured parent. This is a local hypothesis.
