//! One client-owned service thread for facade services; the facade owns guest threads.
//!
//! Native clients run it on a thread of their own with a tokio `LocalSet`. Clients on an
//! injected [`Runtime`] run it with [`Executor::spawn_thread`] and drain the local work it
//! spawned (such as kernel cleanup) before reporting that it stopped.
#[cfg(feature = "sys")]
use std::thread::JoinHandle;
use std::{
    future::Future,
    sync::{Arc, Mutex, OnceLock},
    thread::ThreadId,
};

use futures::future::BoxFuture;
use tokio::sync::{mpsc, oneshot, watch};
#[cfg(feature = "sys")]
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    task::LocalSet,
};
use wlk_host::{Executor, Host, LocalFuture, ThreadStart};
use wlk_pages::SharedPages;

use crate::{Error, Result, runtime::Runtime};

enum Message {
    Start(ThreadStart),
    Stop,
}
#[derive(Default)]
struct State {
    closing: bool,
    active: usize,
    stop_sent: bool,
    failure: Option<String>,
}
struct Inner {
    sender: mpsc::Sender<Message>,
    state: Mutex<State>,
    backend: Backend,
    /// The host kernels and machines run on, viewed from the service thread.
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    host: Arc<dyn Host>,
    thread: Arc<OnceLock<ThreadId>>,
    stopped: watch::Receiver<bool>,
}
enum Backend {
    #[cfg(feature = "sys")]
    Tokio {
        runtime: Handle,
        joined: Mutex<Option<JoinHandle<()>>>,
    },
    Injected {
        runtime: Arc<dyn Runtime>,
        executor: Arc<TrackedExecutor>,
    },
}

#[derive(Clone)]
pub(crate) struct Services(Arc<Inner>);
pub(crate) struct Lease(Arc<Inner>);

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("thread", &self.0.thread)
            .finish_non_exhaustive()
    }
}
impl Services {
    /// Services on a thread of their own, with a tokio runtime.
    #[cfg(feature = "sys")]
    pub(crate) fn new() -> Result<Self> {
        let current = Handle::try_current()
            .ok()
            .filter(|h| h.runtime_flavor() == RuntimeFlavor::MultiThread);
        let (sender, mut receiver) = mpsc::channel(64);
        let (ready, initialized) = std::sync::mpsc::sync_channel(1);
        let (finished, stopped) = watch::channel(false);
        let joined = std::thread::Builder::new()
            .name("wasmer-sdk-services".into())
            .spawn(move || {
                let own = match current.as_ref() {
                    Some(_) => None,
                    None => match tokio::runtime::Builder::new_multi_thread()
                        .enable_all()
                        .thread_name("wasmer-sdk")
                        .build()
                    {
                        Ok(runtime) => Some(runtime),
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    },
                };
                let runtime = current.unwrap_or_else(|| own.as_ref().unwrap().handle().clone());
                if ready
                    .send(Ok((runtime.clone(), std::thread::current().id())))
                    .is_err()
                {
                    return;
                }
                let local = LocalSet::new();
                runtime.block_on(local.run_until(async {
                    while let Some(message) = receiver.recv().await {
                        match message {
                            Message::Start(start) => {
                                tokio::task::spawn_local(async move {
                                    start().await;
                                });
                            }
                            Message::Stop => {
                                receiver.close();
                                break;
                            }
                        }
                    }
                }));
                // Includes detached facade cleanup spawned while an owner retired.
                runtime.block_on(local);
                drop(own);
                finished.send_replace(true);
            })
            .map_err(|error| Error::Initialization {
                message: format!("unable to create SDK services: {error}"),
            })?;
        let (runtime, thread) = initialized
            .recv()
            .map_err(|error| Error::Initialization {
                message: error.to_string(),
            })?
            .map_err(|error| Error::Initialization {
                message: error.to_string(),
            })?;
        Ok(Self(Arc::new(Inner {
            sender,
            state: Mutex::default(),
            backend: Backend::Tokio {
                runtime,
                joined: Mutex::new(Some(joined)),
            },
            host: Arc::new(wlk_host::TokioHost::default()),
            thread: Arc::new(OnceLock::from(thread)),
            stopped,
        })))
    }
    /// Services on `runtime`'s host. Does not block: the service thread records its
    /// identity when it starts, before it runs any submitted work.
    pub(crate) fn with_runtime(runtime: Arc<dyn Runtime>) -> Result<Self> {
        let host = runtime.host();
        let thread = Arc::new(OnceLock::new());
        let (live, _) = watch::channel(0usize);
        let executor = Arc::new(TrackedExecutor {
            host: host.clone(),
            thread: thread.clone(),
            live,
        });
        let (sender, mut receiver) = mpsc::channel::<Message>(64);
        let (finished, stopped) = watch::channel(false);
        let started = thread.clone();
        let service = executor.clone();
        host.executor()
            .spawn_thread(Box::new(move || {
                Box::pin(async move {
                    let _ = started.set(std::thread::current().id());
                    while let Some(message) = receiver.recv().await {
                        match message {
                            Message::Start(start) => service.spawn_local(start()),
                            Message::Stop => {
                                receiver.close();
                                break;
                            }
                        }
                    }
                    // Includes detached facade cleanup spawned while an owner retired.
                    let mut live = service.live.subscribe();
                    let _ = live.wait_for(|count| *count == 0).await;
                    finished.send_replace(true);
                })
            }))
            .map_err(|error| Error::Initialization {
                message: format!("unable to start SDK services: {error}"),
            })?;
        Ok(Self(Arc::new(Inner {
            sender,
            state: Mutex::default(),
            host: Arc::new(TrackedHost {
                inner: host,
                executor: executor.clone(),
            }),
            backend: Backend::Injected { runtime, executor },
            thread,
            stopped,
        })))
    }
    /// The host for machines this client builds: their kernels run on the service thread.
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) fn host(&self) -> Arc<dyn Host> {
        self.0.host.clone()
    }
    fn spawn(&self, future: BoxFuture<'static, ()>) {
        match &self.0.backend {
            #[cfg(feature = "sys")]
            Backend::Tokio { runtime, .. } => {
                runtime.spawn(future);
            }
            Backend::Injected { runtime, .. } => runtime.spawn(future),
        }
    }
    fn lease(&self, cleanup: bool) -> Result<Lease> {
        let mut state = self.0.state.lock().unwrap();
        if state.stop_sent || (state.closing && !cleanup) {
            return Err(Error::ClientClosed);
        }
        state.active = state
            .active
            .checked_add(1)
            .ok_or_else(|| Error::InternalState {
                message: "SDK operation count exhausted".into(),
            })?;
        Ok(Lease(self.0.clone()))
    }
    pub(crate) fn admit(&self) -> Result<Lease> {
        self.lease(false)
    }
    pub(crate) fn retain_cleanup(&self) -> Result<Lease> {
        self.lease(true)
    }
    /// The tokio runtime of a native client; `None` on an injected runtime.
    #[cfg(feature = "sys")]
    pub(crate) fn tokio_handle(&self) -> Option<Handle> {
        match &self.0.backend {
            Backend::Tokio { runtime, .. } => Some(runtime.clone()),
            Backend::Injected { .. } => None,
        }
    }
    #[cfg(feature = "sys")]
    pub(crate) fn handle(&self) -> Handle {
        self.tokio_handle()
            .expect("only native clients use the tokio runtime handle")
    }

    /// Completes once `duration` has passed, on the client's runtime.
    #[cfg_attr(
        not(all(feature = "wasix", any(unix, not(feature = "sys")))),
        allow(dead_code)
    )]
    pub(crate) fn sleep(&self, duration: std::time::Duration) -> BoxFuture<'static, ()> {
        match &self.0.backend {
            #[cfg(feature = "sys")]
            Backend::Tokio { runtime, .. } => {
                // A timer is made for the runtime it is entered in.
                let _entered = runtime.enter();
                Box::pin(tokio::time::sleep(duration))
            }
            Backend::Injected { runtime, .. } => runtime.sleep(duration),
        }
    }

    pub(crate) fn on_service_thread(&self) -> bool {
        self.0.thread.get() == Some(&std::thread::current().id())
    }

    /// The Send factory crosses the boundary; its local future is constructed there.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> LocalFuture<'static, Result<T>> + Send + 'static,
    ) -> Result<T> {
        let lease = self.lease(false)?;
        let (send, result) = oneshot::channel();
        self.0
            .sender
            .send(Message::Start(Box::new(move || {
                Box::pin(async move {
                    let result = work().await;
                    let _ = send.send(result);
                    drop(lease);
                })
            })))
            .await
            .map_err(|_| Error::ClientClosed)?;
        result.await.map_err(|_| Error::Task {
            message: "SDK service operation did not complete".into(),
        })?
    }
    /// A locally constructed supervisor is driven independently of public waiters.
    pub(crate) fn spawn_local(&self, work: LocalFuture<'static, ()>) -> Result<()> {
        if !self.on_service_thread() {
            return Err(Error::InternalState {
                message: "local supervisor requires SDK services".into(),
            });
        }
        let lease = self.lease(true)?;
        let work = Box::pin(async move {
            work.await;
            drop(lease);
        });
        match &self.0.backend {
            #[cfg(feature = "sys")]
            Backend::Tokio { .. } => {
                tokio::task::spawn_local(work);
            }
            Backend::Injected { executor, .. } => executor.spawn_local(work),
        }
        Ok(())
    }
    pub(crate) fn request_close(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.closing = true;
        stop_if_idle(&self.0, &mut state);
    }

    /// User callbacks use the existing multi-thread runtime, never this LocalSet.
    /// The detached task retains its lease through completion and abandoned-result cleanup.
    pub(crate) async fn callback<T: Send + 'static, A: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        abandon: impl FnOnce(T) -> A + Send + 'static,
    ) -> Result<T> {
        let (send, result) = oneshot::channel();
        self.submit_callback(work, abandon, |output| send.send(output))?;
        result.await.map_err(|_| Error::Task {
            message: "filesystem callback did not complete".into(),
        })
    }
    /// A synchronous subscription to the same callback owner. Capacity one and
    /// one delivery mean the completion send never waits for the subscriber.
    pub(crate) fn callback_blocking<T: Send + 'static, A: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        abandon: impl FnOnce(T) -> A + Send + 'static,
    ) -> Result<T> {
        if self.on_service_thread() {
            return Err(Error::InternalState {
                message: "synchronous filesystem access cannot block SDK services".into(),
            });
        }
        let (send, result) = std::sync::mpsc::sync_channel(1);
        self.submit_callback(work, abandon, move |output| {
            send.send(output).map_err(|error| error.0)
        })?;
        let receive = || {
            result.recv().map_err(|_| Error::Task {
                message: "filesystem callback did not complete".into(),
            })
        };
        #[cfg(feature = "sys")]
        if let Ok(handle) = Handle::try_current()
            && handle.runtime_flavor() == RuntimeFlavor::MultiThread
        {
            return tokio::task::block_in_place(receive);
        }
        receive()
    }
    fn submit_callback<T: Send + 'static, A: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        abandon: impl FnOnce(T) -> A + Send + 'static,
        deliver: impl FnOnce(T) -> std::result::Result<(), T> + Send + 'static,
    ) -> Result<()> {
        let lease = self.lease(true)?;
        self.spawn(Box::pin(async move {
            let output = work.await;
            if let Err(output) = deliver(output) {
                abandon(output).await;
            }
            drop(lease);
        }));
        Ok(())
    }
    pub(crate) fn cleanup(
        &self,
        work: impl Future<Output = Result<()>> + Send + 'static,
    ) -> Result<()> {
        let lease = self.lease(true)?;
        let state = self.0.clone();
        self.spawn(Box::pin(async move {
            if let Err(error) = work.await {
                state
                    .state
                    .lock()
                    .unwrap()
                    .failure
                    .get_or_insert_with(|| error.to_string());
            }
            drop(lease);
        }));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn close(&self) -> Result<()> {
        self.request_close();
        self.wait_closed().await
    }

    /// The cleanup owner requests shutdown. Observers only join the service:
    /// taking the state lock again races the release of the last lease, and a
    /// browser main thread cannot park on the worker holding it.
    pub(crate) async fn wait_closed(&self) -> Result<()> {
        let mut stopped = self.0.stopped.clone();
        while !*stopped.borrow_and_update() {
            stopped.changed().await.map_err(|_| Error::Task {
                message: "SDK service thread stopped unexpectedly".into(),
            })?;
        }
        #[cfg(feature = "sys")]
        if let Backend::Tokio { joined, .. } = &self.0.backend
            && let Some(thread) = joined.lock().unwrap().take()
        {
            thread.join().map_err(|_| Error::Task {
                message: "SDK service thread panicked".into(),
            })?;
        }
        if let Some(message) = self.0.state.lock().unwrap().failure.clone() {
            return Err(Error::Task { message });
        }
        Ok(())
    }
}
fn stop_if_idle(inner: &Inner, state: &mut State) {
    if state.closing && state.active == 0 && !state.stop_sent {
        state.stop_sent = true;
        // Every queued Start owns a lease. At zero, the bounded channel has no
        // queued Start and its independent stop notification cannot be full.
        match inner.sender.try_send(Message::Stop) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                unreachable!("idle SDK service channel is full")
            }
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.active -= 1;
        stop_if_idle(&self.0, &mut state);
    }
}

/// The injected host's executor, counting the local work started on the service thread
/// so that closing waits for it, as the native `LocalSet` does.
pub(crate) struct TrackedExecutor {
    host: Arc<dyn Host>,
    thread: Arc<OnceLock<ThreadId>>,
    live: watch::Sender<usize>,
}
impl Executor for TrackedExecutor {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        if self.thread.get() != Some(&std::thread::current().id()) {
            return self.host.executor().spawn_local(future);
        }
        self.live.send_modify(|count| *count += 1);
        let live = self.live.clone();
        self.host.executor().spawn_local(Box::pin(async move {
            future.await;
            live.send_modify(|count| *count -= 1);
        }));
    }
    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        self.host.executor().spawn_blocking(work)
    }
    fn spawn_thread(&self, start: ThreadStart) -> std::io::Result<()> {
        self.host.executor().spawn_thread(start)
    }
}
/// The injected host, with [`TrackedExecutor`] as its executor.
struct TrackedHost {
    inner: Arc<dyn Host>,
    executor: Arc<TrackedExecutor>,
}
impl Host for TrackedHost {
    fn realtime(&self) -> std::time::Duration {
        self.inner.realtime()
    }
    fn monotonic(&self) -> std::time::Duration {
        self.inner.monotonic()
    }
    fn sleep(&self, duration: std::time::Duration) -> LocalFuture<'_, ()> {
        self.inner.sleep(duration)
    }
    fn sleep_until(&self, deadline: std::time::Duration) -> LocalFuture<'_, ()> {
        self.inner.sleep_until(deadline)
    }
    fn sleep_until_range(
        &self,
        deadline: std::time::Duration,
        slack: std::time::Duration,
    ) -> LocalFuture<'_, ()> {
        self.inner.sleep_until_range(deadline, slack)
    }
    fn thread_cpu_time(&self) -> Option<std::time::Duration> {
        self.inner.thread_cpu_time()
    }
    fn thread_cpu_clock(&self) -> Option<Arc<dyn wlk_host::ThreadCpuClock>> {
        self.inner.thread_cpu_clock()
    }
    fn random(&self, buf: &mut [u8]) {
        self.inner.random(buf);
    }
    fn executor(&self) -> &dyn Executor {
        &*self.executor
    }
    fn report(&self, message: &str) {
        self.inner.report(message);
    }
    fn shared_pages(&self, size: u64) -> std::io::Result<Arc<dyn SharedPages>> {
        self.inner.shared_pages(size)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.sender.try_send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[tokio::test]
    async fn shutdown_observers_wait_for_the_final_cleanup_lease() {
        let services = Services::new().unwrap();
        let lease = services.retain_cleanup().unwrap();
        services.request_close();
        assert!(matches!(services.admit(), Err(Error::ClientClosed)));

        let mut first = Box::pin(services.wait_closed());
        let mut second = Box::pin(services.wait_closed());
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        drop(first);
        drop(lease);
        tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .unwrap()
            .unwrap();
        services.wait_closed().await.unwrap();
    }

    #[tokio::test]
    async fn unpolled_callback_never_admits_work_and_releases_its_captured_owner() {
        let services = Services::new().unwrap();
        let owner = Arc::new(());
        let weak = Arc::downgrade(&owner);
        let called = Arc::new(AtomicUsize::new(0));
        let count = called.clone();
        let callback = services.callback(
            async move {
                let _owner = owner;
                count.fetch_add(1, Ordering::SeqCst);
            },
            |()| async {},
        );
        drop(callback);
        assert_eq!(called.load(Ordering::SeqCst), 0);
        assert!(weak.upgrade().is_none());
        services.close().await.unwrap();
    }
    #[tokio::test]
    async fn canceled_callback_subscription_keeps_work_and_abandoned_result_cleanup_owned() {
        let services = Services::new().unwrap();
        let (release, work) = oneshot::channel();
        let (finish_cleanup, cleanup) = oneshot::channel();
        let entered = Arc::new(AtomicUsize::new(0));
        let cleanup_entered = entered.clone();
        let mut waiting = Box::pin(services.callback(
            async move {
                work.await.unwrap();
                7
            },
            move |value| async move {
                assert_eq!(value, 7);
                cleanup_entered.store(1, Ordering::SeqCst);
                cleanup.await.unwrap();
                cleanup_entered.store(2, Ordering::SeqCst);
            },
        ));
        assert!(futures::poll!(&mut waiting).is_pending());
        drop(waiting);
        let mut closing = Box::pin(services.close());
        assert!(futures::poll!(&mut closing).is_pending());
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while entered.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(futures::poll!(&mut closing).is_pending());
        finish_cleanup.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), closing)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(entered.load(Ordering::SeqCst), 2);
    }
    #[test]
    fn closed_external_runtime_rejects_callback_without_losing_its_unpolled_owner() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let services = {
            let _entered = runtime.enter();
            Services::new().unwrap()
        };
        drop(runtime);
        let owner = Arc::new(());
        let weak = Arc::downgrade(&owner);
        let called = Arc::new(AtomicUsize::new(0));
        let count = called.clone();
        let result = services.callback_blocking(
            async move {
                let _owner = owner;
                count.fetch_add(1, Ordering::SeqCst);
            },
            |()| async {},
        );
        assert!(matches!(result, Err(Error::Task { .. })));
        assert_eq!(called.load(Ordering::SeqCst), 0);
        assert!(weak.upgrade().is_none());
        futures::executor::block_on(services.close()).unwrap();
    }
}
