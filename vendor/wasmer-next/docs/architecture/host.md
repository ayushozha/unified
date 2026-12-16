# Host

The kernel never names an async runtime, a clock or an operating system.
Everything it needs from the host comes through the `wlk-host` crate
(`wlk/crates/host`): clocks, timers, entropy, host shared memory, and an
executor that runs background work and guest threads. Embedders pick an
implementation (tokio natively, the JavaScript event loop in a browser) or
supply their own.

## The traits

The kernel takes one `Arc<dyn Host>` (`wlk/crates/host/src/lib.rs`), passed to `Kernel::new`;
the facade takes it in `Machine::with_host`, or uses the tokio host by default.

```rust
pub trait Host: Send + Sync {
    fn realtime(&self) -> Duration;  // CLOCK_REALTIME
    fn monotonic(&self) -> Duration; // CLOCK_MONOTONIC
    fn sleep(&self, duration: Duration) -> LocalFuture<'_, ()>;
    fn sleep_until(&self, deadline: Duration) -> LocalFuture<'_, ()>;
    fn sleep_until_range(&self, deadline: Duration, slack: Duration) -> LocalFuture<'_, ()>;
    fn thread_cpu_time(&self) -> Option<Duration>;
    fn thread_cpu_clock(&self) -> Option<Arc<dyn ThreadCpuClock>>;
    fn random(&self, buf: &mut [u8]);
    fn executor(&self) -> &dyn Executor;
    fn report(&self, message: &str);
    fn shared_pages(&self, size: u64) -> io::Result<Arc<dyn SharedPages>>;
}

pub trait Executor: Send + Sync {
    fn spawn_local(&self, future: LocalFuture<'static, ()>);
    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()>;
    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()>;
}
```

- **Futures are not `Send`**, because the engine's async host calls are not; background work
  is spawned on the current thread's executor.
- **Boxing** happens once per sleep, spawn or blocking call, never per syscall.
- **Defaults degrade gracefully.** `sleep_until_range` defaults to `sleep_until` (no timer
  coalescing), the CPU clocks to `None` (wall-clock accounting), `shared_pages` to
  `Unsupported` (processes keep copies of shared memory), and `spawn_thread` to `Unsupported`
  (`clone` of a thread fails with `EAGAIN`).
- The facade wraps the host in the kernel's `Timekeeper`
  (`wlk/crates/kernel/src/timekeeping.rs`), so `clock_settime` and NTP adjustments move
  the machine's clock, never the host's. Timer slack and time namespaces are kernel matters
  ([kernel.md](kernel.md#waiting-futexes-and-time)).

| Implementation | Feature (`wlk-host`) | Clocks and timers | Executor |
| --- | --- | --- | --- |
| `TokioHost` | `tokio` (facade default) | `SystemTime`, `Instant`; one native timer thread per host with a hard-expiry queue | `spawn_local` needs a `LocalSet`; blocking work on tokio's blocking pool; each guest thread drains its own LocalSet on the caller's multi-thread runtime or a shared multi-thread runtime |
| `WebHost` | `web` | `Date.now()`, `performance.now()`, `setTimeout` | `wasm_bindgen_futures::spawn_local` on one JavaScript event loop; blocking work runs inline and stalls the loop; no guest threads (`spawn_thread` is `Unsupported`) |
| `BrowserHost` | `browser` | As `WebHost`, with deadlines on a separate event-loop worker | Guest threads on coordinator-created workers ([browser.md](browser.md)) |

## Custom executors

An embedder that supplies its own `Executor` must keep polling a worker once it
has started running a guest image: cancelling the guest, cleaning up its
in-progress call and waiting for the rest of its thread group all happen inside
that worker's future. Dropping the caller's handle to a run only requests
cancellation. An executor may refuse a new process or drop a worker that was
never polled, and may drop the old worker once an `execve` has moved the process
to a new one. If the host drops every pending job, cleanup stops where it is.
