//! Dedicated workers over one shared Rust heap. Build with the recipe in
//! `tests/browser/README.md`; this is separate from the single-event-loop WebHost.
//!
//! The JS coordinator is created asynchronously before entering Rust. Only its workers
//! may construct an executor. Engine objects use worker-local envelope callbacks; no
//! wasm-bindgen slab index or JS reference crosses workers through the Rust heap.

// The transport is wasm-only; compile its ownership model natively for regression tests.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod admission;
#[cfg(target_arch = "wasm32")]
mod bridge;
#[cfg(target_arch = "wasm32")]
pub use bridge::*;

// Native tests exercise admission and the scheduler without a JS transport.
#[cfg(not(target_arch = "wasm32"))]
mod bridge {
    use super::{admission::Ticket, io};

    pub(super) fn check_worker() -> io::Result<()> {
        Ok(())
    }

    pub(super) fn jspi_supported() -> bool {
        false
    }

    pub(super) fn dispatch(_: Ticket<'_>, _: bool, _: bool) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

mod scheduler;

use std::{
    io,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Poll, Waker},
};

use crate::{Executor, LocalFuture, ThreadStart};
use admission::{Admissions, Capacity};
pub(crate) use scheduler::drives_this_worker;
pub use scheduler::{Parker, block_on};

static ADMISSIONS: LazyLock<Admissions> = LazyLock::new(Admissions::default);

struct Pool {
    tasks: Arc<Capacity>,
    services: Arc<Capacity>,
    closed: AtomicBool,
}

/// Threaded browser executor. Construction requires a bootstrapped coordinator worker
/// connection (see `coordinator.js`). Limits bound live admissions, including execution;
/// a new child never queues behind an occupied guest worker.
#[derive(Clone)]
pub struct BrowserExecutor {
    pool: Arc<Pool>,
    service: bool,
    jspi: bool,
}

impl BrowserExecutor {
    /// The async JS bootstrap must finish before calling this on a runtime worker.
    pub fn new(task_limit: usize, service_limit: usize) -> io::Result<Self> {
        bridge::check_worker()?;
        Ok(Self {
            pool: Arc::new(Pool {
                tasks: Capacity::new(task_limit),
                services: Capacity::new(service_limit),
                closed: AtomicBool::new(false),
            }),
            service: false,
            jspi: false,
        })
    }

    /// Opt into JSPI task execution. Every task worker probes support before
    /// accepting an admission; reserved service workers keep the blocking driver.
    pub fn with_jspi(task_limit: usize, service_limit: usize) -> io::Result<Self> {
        let mut executor = Self::new(task_limit, service_limit)?;
        if !bridge::jspi_supported() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "WebAssembly JSPI is unavailable",
            ));
        }
        executor.jspi = true;
        Ok(executor)
    }

    /// Whether this task executor requires JSPI Stores and the asynchronous driver.
    pub fn uses_jspi(&self) -> bool {
        self.jspi
    }

    /// Reserved driver capacity. A kernel Host must expose this executor while exec uses
    /// the task executor. Driver-start failure is fatal, so timer/TTY code cannot fall
    /// back onto the blocking worker. No change to the Host/Executor/ThreadStart contract.
    pub fn services(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            service: true,
            jspi: false,
        }
    }

    /// Refuse new admissions. The embedding layer must first stop its Machines, wake
    /// blocked tasks, drain output, and await worker completion before JS shutdown.
    pub fn close(&self) {
        self.pool.closed.store(true, Ordering::Release);
    }

    fn admit(&self, start: ThreadStart) -> io::Result<()> {
        if self.pool.closed.load(Ordering::Acquire) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let capacity = if self.service {
            &self.pool.services
        } else {
            &self.pool.tasks
        };
        let ticket = ADMISSIONS.reserve(capacity, start)?;
        bridge::dispatch(ticket, self.service, self.jspi)
    }
}

/// Spawn a non-Send future on the current worker with bounded admission. The trait's
/// infallible spawn_local makes exhaustion fatal; embedders can use this fallible form.
pub fn try_spawn_local(future: LocalFuture<'static, ()>) -> io::Result<()> {
    scheduler::spawn(future)
}

impl Executor for BrowserExecutor {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        try_spawn_local(future).expect("browser local task capacity exhausted");
    }

    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()> {
        let result = self.admit(start);
        if self.service {
            // Linux kernel/kthread.c:kthread_create_on_node reports creation failure;
            // an indispensable browser driver cannot be scheduled on its blocked caller.
            assert!(
                result.is_ok(),
                "browser kernel driver admission failed: {result:?}"
            );
        }
        result
    }

    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        #[derive(Default)]
        struct Completion {
            done: AtomicBool,
            waker: Mutex<Option<Waker>>,
        }
        let completion = Arc::new(Completion::default());
        let out = completion.clone();
        let result = self.spawn_thread(Box::new(move || {
            Box::pin(async move {
                work();
                out.done.store(true, Ordering::Release);
                let waker = out.waker.lock().unwrap().take();
                if let Some(waker) = waker {
                    waker.wake();
                }
            })
        }));
        Box::pin(async move {
            result.expect("browser blocking worker admission failed");
            std::future::poll_fn(|cx| {
                *completion.waker.lock().unwrap() = Some(cx.waker().clone());
                if completion.done.load(Ordering::Acquire) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_refuses_new_threads_and_services_have_reserved_capacity() {
        let executor = BrowserExecutor::new(0, 1).unwrap();
        assert!(Arc::ptr_eq(&executor.pool, &executor.services().pool));
        assert_eq!(
            executor
                .spawn_thread(Box::new(|| Box::pin(async {})))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        executor.close();
        assert_eq!(
            executor
                .spawn_thread(Box::new(|| Box::pin(async {})))
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    #[should_panic(expected = "browser kernel driver admission failed")]
    fn service_admission_never_falls_back_to_the_calling_worker() {
        BrowserExecutor::new(0, 0)
            .unwrap()
            .services()
            .spawn_thread(Box::new(|| Box::pin(async {})))
            .unwrap();
    }
}
