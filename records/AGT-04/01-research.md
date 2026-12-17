# Save committed episode progress at a fixed interval

## Existing behavior

`origin/main` at 81d8d91 records AGT-04 in SPECIFICATION.md. It has no Rust world SDK. The local AGT-03 branch at 62de97b contains the implementation to extend under `vendor/wasmer-next/lib/sdk/world/src`.

- `lib.rs:521 World::step` runs on a fork. It checks the episode number, result shape, reward and terminal flags before publishing the new state. `World::fork` at line 583 shares the host ledger.
- `persistence.rs:21 World::save` writes one compressed archive. `World::write_checkpoint` at line 47 uses a synchronized temporary file in the destination directory and renames it. `World::restore` at line 60 already restores the episode position.
- `budget.rs:45 World::attach_budget` keeps spending outside snapshots. `persistence/suspend.rs` transfers one owner to a temporary file. Neither saves every N successful turns.

## Scope and alternatives

[Transformers Trainer](https://huggingface.co/docs/transformers/main_classes/trainer) counts steps between saves. Use the SDK's persisted one-based turn instead of maintaining a second counter. A timer can save repeatedly when idle and skip fast turns. Saving after returning a step would let a caller observe success before a required write fails. Adding file paths to World would also let unrelated forks inherit a writer.

Add an opt-in, exclusive Rust episode handle with a single trusted destination. Run each action on a candidate fork. Save before publishing a due turn, including any terminal or truncated result. Keep spending even on write failure. Allow the host to flush before it calls an external tool. Reuse [tempfile publication](https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html#method.persist) through World::save. Give each branch its own path. This gives no distributed writer coordination, external transaction or guarantee after a machine power failure.

## Planned checks

Compare identical calls with and without periodic writes. Check cadence across restores, early terminal turns, rejected transitions, write failures and retries, old files, sibling state, counter overflow and accounting. Measure live process memory, checkpoint size, throughput, ordinary and due-turn latency. Check guest bytes and the result of continuing from disk. Keep the usual step API, on-disk format, compiler and network behavior unchanged.
