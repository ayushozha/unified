# Local checkpoint differences and step diagnostics

The vendored engine's world_slot.rs::WorldSlot::diff_inspect and cow_vfs.rs::WorldStateDiff::to_json_pretty already compare committed memory chunks and mutable globals. The host SDK currently exposes only an immutable memory view. Reading that view cannot reveal changes to non-exported globals or the host episode position.

Add World::diff on the same program only, with before and after episode positions and a combined identity check. Use the existing Rust inspector directly. In Python return a structured dictionary and expose a lazy trace iterator over a private fork using the installed World.step, snapshot and diff methods. Following the [Python iterator protocol](https://docs.python.org/3/library/stdtypes.html#iterator-types), consume one action at a time and stop after the first error or stop flag. Avoid retaining the whole trajectory or executing an extra action. Keep typed faults separate from valid rewards.

Test different programs, zeroed chunks, growth, invisible globals, identical memory with different counters, rewind, terminal and truncated transitions, failure after a write, and isolation from the original world. Measure the explicit inspection cost against a plain step. No inspection work belongs on the normal step path.
