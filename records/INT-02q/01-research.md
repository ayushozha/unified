# INT-02q · Stage a function and its index in one ordered slot entry

## Existing path

Personal main `2cff8de2` has no separate production branch. Searches of the local history of `vendor/wasmer-next/lib/wasix/dylink/src/store.rs`, the SDK and loader notes, open and merged Unified PRs and Linear found no combined staging entry. PRs 2, 3 and 8 concern checkpointing. They leave this file untouched.

In `StagedExports::instantiate`, element segments claim their slots before the new exports bind. `bind_slot` records each new function in two ordered maps with identical keys. A placed slot has only an index until alias resolution requests a rewrite. A duplicate must keep the original function, and a conflicting index must still fail. `apply` publishes in key order. `rollback` clears only the recorded successful writes and prior element placements.

The joint release diagnostic already includes a sorted scan of the rollback prefix and its partial-failure fixture. Pin that exact prior patch as a distinct local prerequisite, SHA-256 `0fee75fa05fac5fe8c9ac7910ce0c490bf57326e845cc9261c8510bf94972e81`. Its sibling graph change deals with initial slot assignment elsewhere. This trial leaves the graph unchanged.

## Evidence and plan

In the joint release warm profile, 387 of 5,746 guest launch samples were inside `StagedExports::bind_slot`. Of those, 144 and 128 were in the two map insertions. This distribution motivates measurement. It cannot predict time saved. The profile digest is `0f540d670402b73c45fc2d5648248cd2d047c80994aa30abcd56dc77a1576113`.

Use the existing Rust ordered-map entry API for a single lookup. Associate the module-local index and an optional pending write with every claimed slot. Preserve placement checks, alias rewrites, rollback order, table ownership, failed writes and duplicate detection. Do not cache a function or a table across stores. Carry the existing slot-failure fixture forward and add a real table test for duplicates and aliases. Verify that the resulting patch applies to the measured source and compare identical checkout phases before any performance claim. The larger entry may cost more on modules with mostly element placements.
