//! Running a future to completion on the calling thread, as a blocking syscall does.

use std::{
    future::Future,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread::Thread,
    time::Duration,
};

/// Lets the embedder say when a browser worker that [`can_block`] would not otherwise allow
/// may block: as the JS SDK does for a guest that cannot suspend (beneath a JavaScript frame,
/// where JSPI cannot suspend it), which would fail otherwise. `probe` is asked at each syscall.
/// What the syscall waits for may need the worker's own event loop, which runs nothing while
/// it blocks, and then never comes: `warn` is told, about every [`BLOCKING_WARNING`] that
/// nothing wakes the thread, how long it has waited. Only the first call counts, and only on
/// threaded wasm32.
pub fn set_thread_blocking(probe: fn() -> bool, now: fn() -> Duration, warn: fn(Duration)) {
    let _ = THREAD_BLOCKING.set(ThreadBlocking { probe, now, warn });
}

/// The embedder's say whether a syscall blocks its thread, and its warning that one still does.
struct ThreadBlocking {
    probe: fn() -> bool,
    now: fn() -> Duration,
    warn: fn(Duration),
}

static THREAD_BLOCKING: std::sync::OnceLock<ThreadBlocking> = std::sync::OnceLock::new();

/// How long a thread blocks, unwoken, between warnings ([`set_thread_blocking`]).
pub const BLOCKING_WARNING: Duration = Duration::from_secs(30);

// The native fast path is constant, with no TLS access or SDK callback.
const EVENT_LOOP: bool = cfg!(target_family = "wasm");

fn thread_blocking() -> Option<&'static ThreadBlocking> {
    if EVENT_LOOP && cfg!(target_feature = "atomics") {
        THREAD_BLOCKING.get()
    } else {
        None
    }
}

/// How a guest can wait on the calling thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitMode {
    /// A guest can park its thread. Give it a separate thread from the I/O driver.
    Park,
    /// Already on a worker that can block. Nested calls must complete without
    /// waiting for the worker's own event loop.
    Worker,
    /// Yield to the event loop while the operation is pending.
    Suspend,
}

impl WaitMode {
    /// Recheck on each entry. An SDK callback can temporarily prevent suspension.
    #[inline]
    pub fn current() -> Self {
        if !EVENT_LOOP {
            return Self::Park;
        }
        #[cfg(feature = "browser")]
        if crate::browser::drives_this_worker() {
            return Self::Worker;
        }
        if thread_blocking().is_some_and(|policy| (policy.probe)()) {
            Self::Worker
        } else {
            Self::Suspend
        }
    }
}

/// Whether a syscall can wait in [`block_on`] on this thread.
#[inline]
pub fn can_block() -> bool {
    WaitMode::current() != WaitMode::Suspend
}

/// Runs `future` to completion on this thread, parking the thread while it is pending, as a
/// Linux task sleeps in a syscall on its own kernel stack. Whatever wakes the future unparks
/// the thread, from any thread.
///
/// Nothing else runs on this thread meanwhile, tasks of an executor it drives included, so
/// what the future waits for must be done elsewhere. With the `tokio` feature the future runs
/// outside tokio's cooperative budget: an exhausted budget makes tokio's resources wake their
/// task and return `Pending` until the task yields to the runtime, which a blocked thread never
/// does.
///
/// On a browser worker that [`can_block`], this is [`crate::browser::block_on`], which runs
/// the worker's own tasks while it waits. Call it in a browser only where [`can_block`] holds.
pub fn block_on<F: Future>(future: F) -> F::Output {
    #[cfg(feature = "browser")]
    if EVENT_LOOP && crate::browser::drives_this_worker() {
        return crate::browser::block_on(future);
    }
    #[cfg(feature = "tokio")]
    let future = tokio::task::unconstrained(future);
    // Register the real waker on the first poll. Reuse it across successive calls,
    // but a nested import must leave its caller's wake flag alone.
    thread_local! {
        static PARKER: std::cell::RefCell<Parker> = std::cell::RefCell::new(Parker::new());
    }
    PARKER.with(|parker| match parker.try_borrow_mut() {
        Ok(mut parker) => parker.run(future),
        Err(_) => Parker::new().run(future),
    })
}

struct Parker {
    unpark: Arc<Unpark>,
    waker: Waker,
}

impl Parker {
    fn new() -> Self {
        let unpark = Arc::new(Unpark {
            thread: std::thread::current(),
            woken: AtomicBool::new(false),
        });
        Self {
            waker: Waker::from(unpark.clone()),
            unpark,
        }
    }

    fn run<F: Future>(&mut self, future: F) -> F::Output {
        let mut future = pin!(future);
        let mut cx = Context::from_waker(&self.waker);
        self.unpark.woken.store(false, Ordering::Relaxed);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
            if self.unpark.woken.swap(false, Ordering::Acquire) {
                // A self-wake (sched_yield) gives another thread a turn.
                std::thread::yield_now();
            } else if let Some(policy) = thread_blocking() {
                let start = (policy.now)();
                let mut next = BLOCKING_WARNING;
                while !self.unpark.woken.swap(false, Ordering::Acquire) {
                    // A stale unpark token or spurious wake is not a timeout.
                    let elapsed = (policy.now)().saturating_sub(start);
                    if elapsed >= next {
                        (policy.warn)(elapsed);
                        next = elapsed + BLOCKING_WARNING;
                    }
                    std::thread::park_timeout(next - elapsed);
                }
            } else {
                while !self.unpark.woken.swap(false, Ordering::Acquire) {
                    std::thread::park();
                }
            }
        }
    }
}

struct Unpark {
    thread: Thread,
    woken: AtomicBool,
}

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        if self.thread.id() != std::thread::current().id() {
            self.thread.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::block_on;
    use std::{
        future::poll_fn,
        sync::{Arc, Mutex},
        task::{Poll, Waker},
        time::Duration,
    };

    #[test]
    fn a_ready_future_returns_at_once() {
        assert_eq!(block_on(async { 7 }), 7);
    }

    /// A future another thread wakes, once.
    fn woken_later(delay: Duration) -> impl Future<Output = ()> {
        let slot: Arc<Mutex<(bool, Option<Waker>)>> = Arc::default();
        let waker_slot = Arc::clone(&slot);
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let mut slot = waker_slot.lock().unwrap();
            slot.0 = true;
            if let Some(waker) = slot.1.take() {
                waker.wake();
            }
        });
        poll_fn(move |cx| {
            let mut slot = slot.lock().unwrap();
            if slot.0 {
                Poll::Ready(())
            } else {
                slot.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        })
    }

    #[test]
    fn another_thread_ends_the_wait() {
        block_on(woken_later(Duration::from_millis(20)));
    }

    #[test]
    fn a_nested_wait_keeps_the_wake_of_the_outer_one() {
        let mut first = true;
        block_on(poll_fn(|cx| {
            if !std::mem::take(&mut first) {
                return Poll::Ready(());
            }
            // The nested wait must not clear the outer wake, even if it
            // consumes the thread's unpark token.
            cx.waker().wake_by_ref();
            block_on(woken_later(Duration::from_millis(10)));
            Poll::Pending
        }));
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn tokio_budget_does_not_stall_a_blocked_task() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for i in 0..1000 {
            tx.send(i).unwrap();
        }
        drop(tx);
        let sum = block_on(async move {
            let mut sum = 0;
            while let Some(i) = rx.recv().await {
                sum += i;
            }
            sum
        });
        assert_eq!(sum, (0..1000).sum::<i32>());
    }
}
