//! A process's first image on a host thread of its own.
//!
//! On native a syscall blocks its host thread while it waits, as a Linux syscall does
//! (`wasix_exec`'s syscall imports). A guest run on its caller's thread would stop that thread
//! from driving what the guest waits for: its runtime's I/O and timers, its local tasks.

use std::{
    future::poll_fn,
    io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Poll, Waker},
};

use crate::{Executor, Host, LocalFuture, Running, Stack, TaskHost, TaskId, ThreadStart};
use wlk_wait::{NoInterrupt, PollMask, WaitQueue, wait_event};

/// Exec releases a task before its loader cleanup and worker future finish.
#[derive(Default)]
pub(super) struct Workers {
    active: AtomicUsize,
    changed: WaitQueue,
}

impl Workers {
    fn enter(self: &Arc<Self>) -> Active {
        self.active.fetch_add(1, Ordering::Relaxed);
        Active(self.clone())
    }

    // An owning-thread hook starts the worker inside exec. Count that worker
    // at admission, so cancellation of the outer waiter cannot end the count.
    pub(super) fn owning_host(self: &Arc<Self>, host: &Arc<dyn Host>) -> Arc<dyn Host> {
        Arc::new(TaskHost {
            host: host.clone(),
            executor: Arc::new(Tracked {
                host: host.clone(),
                workers: self.clone(),
            }),
        })
    }

    pub(super) async fn drain(&self) {
        wait_event(
            &self.changed,
            || (self.active.load(Ordering::Acquire) == 0).then_some(()),
            &NoInterrupt,
        )
        .await
        .expect("uninterruptible drain");
    }
}

struct Active(Arc<Workers>);

impl Drop for Active {
    fn drop(&mut self) {
        if self.0.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.changed.wake(PollMask::empty());
        }
    }
}

struct Tracked {
    host: Arc<dyn Host>,
    workers: Arc<Workers>,
}

impl Executor for Tracked {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        self.host.executor().spawn_local(future);
    }

    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        self.host.executor().spawn_blocking(work)
    }

    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()> {
        let active = self.workers.enter();
        self.host.executor().spawn_thread(Box::new(move || {
            let run = start();
            Box::pin(async move {
                let _active = active;
                run.await
            })
        }))
    }
}

struct Worker {
    _active: Active,
    syscalls: Arc<Stack>,
    task: TaskId,
    finished: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Also covers a refused start or a factory dropped without polling.
        if !self.finished {
            super::abandon(&self.syscalls.inner, self.task);
        }
    }
}

struct Cancel<'a>(&'a crate::Kernel, Option<TaskId>);
impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        if let Some(task) = self.1 {
            let _ = self.0.kill(task, wlk_abi::Signal::SIGKILL);
        }
    }
}

/// Runs the future `run` builds on a new host thread ([`crate::Executor::spawn_thread`]) and waits for
/// its output. A host that starts no threads at all runs it here: its caller's thread is the
/// guest's, and must not be one that drives what the guest waits for. Fails when the host
/// could not start a thread, or the thread ended without the output.
pub(crate) async fn run<T: Send + 'static, F>(running: &mut Running<'_>, run: F) -> io::Result<T>
where
    F: FnOnce() -> LocalFuture<'static, T> + Send + 'static,
{
    let machine = running.machine;
    let executor = machine.task_host.executor();
    let worker = Worker {
        _active: machine.workers.enter(),
        syscalls: machine.syscalls.clone(),
        task: running.task,
        finished: false,
    };
    running.released = true;
    let run = move || -> LocalFuture<'static, T> {
        Box::pin(async move {
            let mut worker = worker;
            let result = run().await;
            worker.finished = true;
            result
        })
    };
    let slot = Arc::new(Mutex::new(Slot {
        output: None,
        gone: false,
        waker: None,
    }));
    let sender = Sender(slot.clone());
    // Shared with the thread's start, so that a host that refuses it gives `run` back.
    let start = Arc::new(Mutex::new(Some(run)));
    let started = start.clone();
    let spawned = executor.spawn_thread(Box::new(move || {
        let run = started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let run = run.expect("a thread's start runs once")();
        Box::pin(async move { sender.send(run.await) })
    }));
    if let Err(error) = spawned {
        let run = start.lock().unwrap_or_else(PoisonError::into_inner).take();
        return match run {
            Some(run) if error.kind() == io::ErrorKind::Unsupported => Ok(run().await),
            _ => Err(error),
        };
    }
    // Dropping only the waiter must never release a live kernel task.
    let mut cancel = Cancel(&machine.syscalls.inner, Some(running.task));
    let result = poll_fn(|cx| {
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(output) = slot.output.take() {
            return Poll::Ready(Ok(output));
        }
        if slot.gone {
            return Poll::Ready(Err(io::Error::other(
                "the guest's thread ended without its result",
            )));
        }
        slot.waker = Some(cx.waker().clone());
        Poll::Pending
    })
    .await;
    cancel.1 = None;
    result
}

struct Slot<T> {
    output: Option<T>,
    /// The sender is gone: the output is in `output`, or will never be.
    gone: bool,
    waker: Option<Waker>,
}

struct Sender<T>(Arc<Mutex<Slot<T>>>);

impl<T> Sender<T> {
    fn send(self, output: T) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).output = Some(output);
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            slot.gone = true;
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}
