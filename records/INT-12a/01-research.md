# Cancel offline tool-driven guests when an async caller goes away

The main tree has no equivalent Python SDK command bridge. The local vendor/wasmer-next/lib/sdk/rl-python/src/commands/rpc.rs::execute kills and waits after a failed frame or timeout. It cannot receive an earlier stop request. Its Monty feed loop can be waiting for Python while a calling task is cancelled. An asyncio future or thread cancellation alone cannot stop the guest. The native SDK in lib/sdk/native/src/process.rs::Process::terminate already selects a completion event or a timer, then kills and waits when needed. No existing exec_rpc cancellation API was found in the SDK, repository records, PRs or related tickets.

Add a monotonic cancellation flag using [Tokio watch](https://docs.rs/tokio/latest/tokio/sync/watch/) with a scoped subscription and biased select. Use the existing process cleanup and retain prior results. A host callback is trusted synchronous code and needs its own cancellation. Avoid a per-message polling timer and global shutdown. Give the Monty checkout an optional token. Keep FastMCP's async provider in the next change.

Test cancellation before dispatch and while the guest is busy, retained replay, idempotence and recovery. Compare identical successful commands with and without the optional cancellation listener. Report stop latency independently from successful command times.
