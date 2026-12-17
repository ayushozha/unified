# AGT-05 · Restore the last committed episode after worker failure

## Existing behavior

Private main 81d8d91 has an in-process rewind in `benchmarks/omniworld/engine/src/py_vm.rs`. Its feature register asks for a supervisor that restores from disk after a process failure. The native `wasmer-world` library in this checkout is local work. No separate production or integration ref exists. The private PR and Linear search for AGT-05 found no dedicated supervisor. The relevant merged checkpoint review concerned validating metadata before allocating and honoring module identity. The local library already checks these through `persistence.rs::restore_checked`.

The new branch starts at c0591c3. I checked the long-horizon agent chapter, native SDK index and implementation, persistence, budget ledger, policy and record crates and earlier checkpoint tests. The existing `World::save` replaces files atomically. `World::restore` checks module identity, limits, archive integrity and episode state before updating the receiver. `Checkpointed::step` saves terminal and scheduled turns. None waits for or replaces a worker process. `AgentBudget` is intentionally shared outside the guest checkpoint, and cannot cross a process boundary in memory.

## Decision and boundary

Use the existing checkpoint and Rust standard library [child-process lifecycle](https://doc.rust-lang.org/std/process/struct.Child.html), [environment control](https://doc.rust-lang.org/std/process/struct.Command.html#method.env_clear) and [advisory file lock](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock). Lock a separate stable file because every checkpoint write may replace its inode. Scope recovery to a trusted, local, non-daemonizing worker and a branch-specific checkpoint in a private directory. Exclude process-local budgets. No guest command launch, shell interpretation, remote service, credential injection or automatic retry of external effects. Preserve command configuration under host control. Pure episode state can replay. Payments, email and other irreversible calls need external idempotency.

## Verification

Test real child exits before and after saving, a timeout, truncated and terminal episodes, corrupt or missing files, identity mismatch, no-progress success, backward progress, concurrent writers, exhausted retries, and a metered parent. Compare every recovered result to an uninterrupted episode. Include process startup and disk recovery in timing and record limits separately. Parent loss, machine power loss and a fleet daemon are outside this change.
