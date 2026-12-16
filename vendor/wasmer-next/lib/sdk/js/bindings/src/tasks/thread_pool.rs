use std::io;

use futures::future::{BoxFuture, LocalBoxFuture};
use instant::Duration;
use wlk_host::{Executor, LocalFuture, ThreadStart};

use crate::tasks::{Scheduler, SchedulerMessage};

/// The default per-worker budget of dead guest memory (wasmer-sdk#547).
pub(crate) const DEFAULT_GUEST_MEMORY_GC_BUDGET: u64 = 192 * 1024 * 1024;

/// How the pool runs WASIX threads, from the client options.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PoolOptions {
    /// Run every WASIX thread on a dedicated worker that stops when the
    /// thread exits, disposing its isolate and the guest memory with it.
    pub(crate) worker_per_thread: bool,
    /// Bytes of finished guests' memory a pooled worker may keep before it
    /// runs a garbage collection (or retires, where it cannot collect).
    /// 0 leaves collection to the JavaScript engine.
    pub(crate) guest_memory_gc_budget: u64,
}

impl Default for PoolOptions {
    fn default() -> Self {
        PoolOptions {
            worker_per_thread: false,
            guest_memory_gc_budget: DEFAULT_GUEST_MEMORY_GC_BUDGET,
        }
    }
}

/// A handle to a threadpool backed by Web Workers. Shared via `Arc`; closing
/// happens on drop or through [`ThreadPool::close`].
#[derive(Debug)]
pub struct ThreadPool {
    scheduler: Scheduler,
}

const CROSS_ORIGIN_WARNING: &str = r#"You can only run packages from "Cross-Origin Isolated" websites. For more details, check out https://docs.wasmer.io/javascript-sdk/explainers/troubleshooting#sharedarraybuffer-and-cross-origin-isolation"#;

impl ThreadPool {
    pub(crate) fn new(options: PoolOptions) -> Self {
        if let Some(cross_origin_isolated) =
            crate::worker_utils::GlobalScope::current().cross_origin_isolated()
        {
            // Browsers require cross-origin isolation for SharedArrayBuffer;
            // the Node entrypoint reports `None` here and skips the warning.
            web_sys::console::assert_with_condition_and_data_1(
                cross_origin_isolated,
                &wasm_bindgen::JsValue::from_str(CROSS_ORIGIN_WARNING),
            );
        }

        let sender = Scheduler::spawn(options);
        ThreadPool { scheduler: sender }
    }

    /// Run an `async` function to completion on the threadpool.
    pub fn spawn(
        &self,
        task: Box<dyn FnOnce() -> LocalBoxFuture<'static, ()> + Send>,
    ) -> io::Result<()> {
        self.send(SchedulerMessage::SpawnAsync(task))
    }

    /// A timer on the dedicated timer worker, so that a thread which blocks its
    /// worker still has its timers fire.
    pub fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        // A zero timeout is a non-blocking poll, not a timer.
        if time.is_zero() {
            return Box::pin(std::future::ready(()));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let millis = time.as_millis().clamp(1, i32::MAX as u128) as i32;
        let _ = self.send(SchedulerMessage::Timer(super::timer::Timer {
            millis,
            completion: tx,
        }));
        Box::pin(async move {
            let _ = rx.await;
        })
    }

    /// Send a message to the scheduler.
    ///
    /// A failure means the pool is shut down. It must surface as an ordinary
    /// error: a panic here would abort the whole wasm module.
    pub(crate) fn send(&self, msg: SchedulerMessage) -> io::Result<()> {
        self.scheduler
            .send(msg)
            .map_err(|error| io::Error::other(format!("the thread pool is shut down: {error}")))
    }

    pub async fn close_and_wait(&self) -> Result<(), anyhow::Error> {
        self.scheduler.close_and_wait().await
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        // `ThreadPool` is intentionally not `Clone`: the pool is shared as
        // `Arc<ThreadPool>`, so this drop runs exactly once and may close the
        // scheduler. Without it, a client that never calls `shutdown()` would
        // leak the workers and keep a Node process alive forever.
        tracing::debug!("Terminating ThreadPool");
        self.scheduler.close();
    }
}

/// Guest threads and blocking work run on pool workers; local futures stay on the
/// calling worker's event loop.
impl Executor for ThreadPool {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(future);
    }

    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = self.send(SchedulerMessage::SpawnBlocking(Box::new(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            let _ = tx.send(outcome);
        })));
        Box::pin(async move {
            if let Err(error) = sent {
                panic!("blocking host work did not run: {error}");
            }
            match rx.await {
                Ok(Ok(())) => {}
                Ok(Err(panic)) => std::panic::resume_unwind(panic),
                Err(_) => panic!("blocking host work did not run: its worker stopped"),
            }
        })
    }

    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()> {
        self.send(SchedulerMessage::SpawnThread(start))
    }
}

#[cfg(test)]
mod tests {
    use futures::{FutureExt, channel::oneshot};
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;
    use crate::worker_utils::GlobalScope;

    #[wasm_bindgen_test]
    async fn spawned_tasks_can_communicate_with_the_main_thread() {
        let pool = ThreadPool::new(PoolOptions::default());
        let (sender, receiver) = oneshot::channel();

        pool.spawn(Box::new(move || {
            Box::pin(async move {
                sender.send(42_u32).unwrap();
            })
        }))
        .unwrap();

        assert_eq!(receiver.await.unwrap(), 42);
        pool.close_and_wait().await.unwrap();
    }

    /// Regression test for wasmer-js#355: a worker must be marked busy before
    /// another interdependent blocking task can be assigned to it.
    #[wasm_bindgen_test]
    async fn spawn_interdependent_blocking_tasks_out_of_order() {
        let (sender_1, receiver_1) = oneshot::channel();
        let (sender_2, mut receiver_2) = oneshot::channel();
        let pool = ThreadPool::new(PoolOptions::default());

        let first_task = Box::new(move || sender_1.send(()).unwrap());
        let second_task = Box::new(move || {
            futures::executor::block_on(receiver_1).unwrap();
            sender_2.send(()).unwrap();
        });

        pool.send(SchedulerMessage::SpawnBlocking(second_task))
            .unwrap();
        pool.send(SchedulerMessage::SpawnBlocking(first_task))
            .unwrap();

        let timeout = JsFuture::from(GlobalScope::current().sleep(1000));
        futures::select! {
            _ = timeout.fuse() => panic!("interdependent blocking tasks deadlocked"),
            _ = receiver_2 => {}
        }
        pool.close_and_wait().await.unwrap();
    }
}
