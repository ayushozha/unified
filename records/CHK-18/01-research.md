# CHK-18 · Consistent checkpoint across a group and its switch

At 81d8d915 vendor/wasmer-next/wlk/crates/checkpoint/src/lib.rs has only
a reservation comment. crates/kernel/src/tests.rs::FlatMemory (18–70)
keeps a test guest's real addressable bytes in a RefCell. The kernel is an
owner of live handles, not a serializable value. In the separate engine,
vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs::WorldSlot::clone
(38) shares its memory, whereas fork_cow (95) creates an independent branch.
The WLK boundary prohibits importing the engine. CHK-17 captures the virtual
switch and preflights every endpoint but requires paused participants.

Use a host-side barrier implemented with standard Rust RwLock::try_read,
try_write and Mutex::try_lock. Independent participants can run at the same
time. One checkpoint writer excludes every step including reentrant calls.
Return a typed busy result instead of sleeping or waiting inside a syscall.
Let the embedder expose the complete reversible state of each paused world
and explicitly fork it. Avoid an implicit Clone bound that could alias
writable buffers. Prepare every replacement before touching any state.
Commit a series of infallible swaps inside the switch's prevalidated commit
window before notifications. A dropped, stale or foreign image cannot be
restored into another group. An interrupted participant invalidates capture.

Test simultaneous admissions, contention, member fork refusal midway, invalid
membership, network rejection, repeated branch rewinds and direct queue reads
by multiple live WLK kernels. Compare replaying a fixed transfer from an
earlier state with restoring the in-flight snapshot. Record exact payload
parity and memory costs. This is an in-process, fixed-topology barrier API.
It does not add a guest checkpoint import or assume all live OS handles can
be recreated. Test an actual engine slot outside the WLK workspace as well.
