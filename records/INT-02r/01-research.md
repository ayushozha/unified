# INT-02r · Reuse one checked table layout per prepared library

## Current behavior

Personal main `2cff8de2` has no separate production branch. The loader sources, SDK and loader notes, Unified PRs and Linear search did not identify an existing layout cache. PRs 2, 3 and 8 concern checkpointing and leave this path untouched. Use local INT-02l source `23055ce06629bc02b241f5c346a845411869cf90` as the closest existing bounded native preparation cache. Pin the measured `sdk-slot-graph.patch` separately as the control (SHA-256 `1cb6dad803b0d34c1a8798d03b3dc7d3ef847abafcb75e87b07a3d8bb56e2410`). INT-02q addresses a separate live export staging step.

In `vendor/wasmer-next/lib/wasix/dylink/src/runtime/cache.rs`, `DylinkCache::library` returns fresh working copies of a prepared template. In `runtime/graph.rs`, `Graph::assign_slots` reconstructs two ordered maps on every copy. The previous control already removed a duplicate export lookup. The warm joint profile still attributes 637 of 5,746 launch samples to this function (324 main, 313 side). The raw sample file SHA-256 is `0f540d670402b73c45fc2d5648248cd2d047c80994aa30abcd56dc77a1576113`. Samples indicate where to measure. They do not measure expected savings.

## Scope and alternatives

The inputs to `Module::initial_globals` and `Module::placements` in `metadata.rs` come from the immutable module and `graph::infrastructure` with zero stack and TLS values. Only the library's memory base, table base and incoming cursor vary. The assignment procedure checks reservation bounds, sentinel slots, overlap and arithmetic overflow. Later consumers in `runtime/{mod,load,startup,graph}.rs` only read the finished maps. Storing a live table or a whole graph would mix instances and stores. Copying each map would still allocate every node.

Reuse immutable ordered maps and the resulting cursor for one exact successful input per eligible native template. Bind the cell to the original metadata allocation before the first use, as a replacement could have a different upper bound. Keep the existing checked path for changed inputs, failures, disabled retention and competing first calls. Use the existing library cache lifetime and precharge map storage, allocation headers and the cell before admission. Decline the optional layout when only the template fits. A successful placement claims at most the reserved table size in each map, with at most one additional index per export.

Tests should exercise library reordering, base and cursor changes, failed assignment and rollback, metadata replacement, concurrent first use, charge limits and eviction. Verify the independent diff against the measured control with its test-only helper patch. Track extra memory and eviction pressure alongside the identical fresh-checkout measurements. This changes internal data structures only. A sandbox still creates its own tables, instances, an independent cursor, writes and rollback state.
