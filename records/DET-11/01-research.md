# DET-11 · Record and replay host callback results

Main 81d8d915 has only the reserved record crate. The local DET-05 base adds
Recorder::append, export and decode in vendor/wasmer-next/wlk/crates/record/src/lib.rs
(lines 93, 133 and 197). Its Step event has application bytes but no host call
identity, outcome kind or cancellation. trace/src/lib.rs::Trace::lookup_host
(11–24) is DNS. kernel/src/entry.rs::SyscallEntry::lookup_host (154–181)
checks whether the DNS shortcut may run. Neither hook is a general tool
dispatcher. Do not repurpose DNS or enable any new host capability.

[Pydantic Monty's suspension API](https://pydantic.dev/docs/monty/api/python/suspend_resume/)
distinguishes named external calls, supplied results, errors and pending work.
Implement the recording boundary beneath a language adapter. The adapter owns
argument serialization and permission checks. Store task, name and digest of
the exact request bytes. A settled reply can carry arbitrary return or exception
bytes, a missing lookup or a cancellation. This is not the Python adapter.

Extend the compact stream with two tags after its existing variants. Reserve a
call index before invoking a callback. Record cancellation on drop and never
hold the recorder mutex during user work. If a result cannot be recorded after
a side effect, distinguish that from failure before invocation and preserve the
actual reply for the caller. Reject cross-kind completions even with a fresh
digest. Replaying accepts no live provider. Consume the callback subsequence in
original start and completion order, fail on mismatches without advancing,
and share immutable data across independent branch cursors. Test interleaving,
missing and empty values, cancellation, ordered identical requests, overflow,
faults, and that replay cannot issue side effects. Compare live versus replayed
return bytes, latency and memory in separate processes.
