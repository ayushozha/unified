# DET-05 · Bounded event recording

Unified main 81d8d915 has a comment in vendor/wasmer-next/wlk/crates/record/src/lib.rs.
There is no recorder. The existing trace/src/lib.rs::Trace::call (26–36)
prints each result on completion. Its human log omits calls cancelled before a
result and cannot reconstruct entry order when two tasks overlap.

The generated syscalls/src/generated.rs provides Syscall::nr (7189),
Syscall::args (7531), SyscallRet::to_raw (6843), dispatch (11676), Layer and
Layered (13514–13546). The WASIX extensions have no Linux number. ReflectSignature,
ClosurePrepare and DlOpen each have a seventh argument beyond the six registers.
Preserve it and distinguish every extension. Keep the guest ABI unchanged.
Use the existing MaybeFuture::map (syscalls/src/future.rs) to preserve immediate
completion. Record entry before dispatch, completion on success or error, and
cancellation when a pending continuation drops. Never hold a lock over dispatch
or an await. Preserve all eight SysErr alternatives, including guest unwind.

Use a per-environment, opt-in layer. Export numbered call entries and exits plus
explicit trajectory input, output and state changes. Recording pointers as
register values preserves kernel validation order. Reading arbitrary guest
targets ahead of a syscall could turn EBADF into EFAULT and leak guest secrets.
The embedder supplies the actual step bytes it permits for export. These events
are not a memory snapshot or an automatic replay of arbitrary I/O.

Follow vnet/src/provider.rs::encode and decode (133–156) and the workspace's
pinned bincode 2.0.1. Use compact integers and borrowed slices with a versioned
envelope and SHA-256 corruption check. Limit both bytes and event count.
Incomplete or overflowed recordings must never masquerade as complete.
Forward guest results unchanged when recording fails. Test invalid lengths,
unknown versions, reordered completions, truncation, quota exhaustion, empty
steps, isolation and actual pipe calls through the kernel. Compare layered
versus plain execution on identical inputs. No new default runtime layer,
external storage, host permission, generated code or C ABI change.
