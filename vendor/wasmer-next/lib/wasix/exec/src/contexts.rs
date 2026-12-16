//! Explicit context switches retain each context's call on the owning runner. Every context is
//! a call of its own on the shared store, which a call that waits does not hold.

use crate::asyncify::Access;
use std::{
    collections::BTreeMap,
    future::{Future, poll_fn},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    task::Poll,
};
use wasmer::{Function, FunctionEnv, RuntimeError, SharedStore};
use wlk_syscalls::{Control, Errno, LocalFuture, SysResult, Syscalls, TaskId};

use crate::{Entry, ExecEnv, ImportEnv};

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Active,
    Suspended,
}

pub(crate) struct Shared {
    task: TaskId,
    owner: std::thread::ThreadId,
    /// The context the instance runs, which every syscall reads ([`Shared::current`]); only the
    /// owner's thread changes it.
    current: AtomicU64,
    state: Mutex<State>,
}
struct State {
    next: u64,
    active: u64,
    contexts: BTreeMap<u64, Status>,
    pending: Vec<(u64, Function)>,
    closed: bool,
    original_error: Option<(u64, RuntimeError)>,
    terminal: Option<Result<(), RuntimeError>>,
    next_error: u64,
}
impl Shared {
    fn new(task: TaskId) -> Arc<Self> {
        Arc::new(Self {
            task,
            owner: std::thread::current().id(),
            current: AtomicU64::new(0),
            state: Mutex::new(State {
                next: 1,
                active: 0,
                contexts: BTreeMap::from([(0, Status::Active)]),
                pending: Vec::new(),
                closed: false,
                original_error: None,
                terminal: None,
                next_error: 0,
            }),
        })
    }

    pub(crate) fn task(&self) -> TaskId {
        self.task
    }

    pub(crate) fn current(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    pub(crate) fn error_order(&self) -> u64 {
        let mut state = lock(&self.state);
        let order = state.next_error;
        state.next_error = order.checked_add(1).expect("context error order exhausted");
        order
    }

    pub(crate) fn retired_error(&self, id: u64, order: u64, error: RuntimeError) {
        let previous = {
            let mut state = lock(&self.state);
            if (state.closed || !state.contexts.contains_key(&id))
                && state
                    .original_error
                    .as_ref()
                    .is_none_or(|(previous, _)| order < *previous)
            {
                state.original_error.replace((order, error))
            } else {
                Some((order, error))
            }
        };
        drop(previous);
    }

    /// The attachment owner calls this only after physical roots and the Store
    /// fence have settled. Release every transport clone before owned downcasts.
    pub(crate) fn resolve(&self, result: Result<(), RuntimeError>) -> Result<(), RuntimeError> {
        let (terminal, retired) = {
            let mut state = lock(&self.state);
            (state.terminal.take(), state.original_error.take())
        };
        if let Some(Err(error)) = terminal {
            // Cooperation can fail while logical context retirement is pending.
            // The already-owned guest outcome remains primary in that case.
            drop(result);
            drop(retired);
            return Err(error);
        }
        match result {
            Err(error) => {
                drop(retired);
                Err(error)
            }
            Ok(()) => retired.map_or(Ok(()), |(_, error)| Err(error)),
        }
    }

    fn close(&self) {
        let pending = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.contexts.clear();
            std::mem::take(&mut state.pending)
        };
        drop(pending);
    }

    fn check(&self) -> SysResult<()> {
        let state = lock(&self.state);
        if self.owner != std::thread::current().id()
            || state.closed
            || !state.contexts.contains_key(&self.current())
        {
            return Err(Errno::EOPNOTSUPP.into());
        }
        Ok(())
    }

    pub(crate) fn reserve(&self) -> SysResult<u64> {
        self.check()?;
        let mut state = lock(&self.state);
        let id = state.next;
        state.next = id.checked_add(1).ok_or(Errno::EOVERFLOW)?;
        Ok(id)
    }

    pub(crate) fn create(&self, id: u64, function: Function) -> SysResult<()> {
        self.check()?;
        let mut state = lock(&self.state);
        state.contexts.insert(id, Status::Suspended);
        state.pending.push((id, function));
        Ok(())
    }

    pub(crate) async fn switch(&self, id: u64) -> SysResult<()> {
        self.check()?;
        let current = {
            let mut state = lock(&self.state);
            let current = self.current();
            if id == current {
                return Ok(());
            }
            if state.contexts.get(&id) != Some(&Status::Suspended) {
                return Err(Errno::EINVAL.into());
            }
            state.contexts.insert(current, Status::Suspended);
            state.contexts.insert(id, Status::Active);
            state.active = id;
            current
        };
        poll_fn(|_| {
            let state = lock(&self.state);
            if state.contexts.get(&current) == Some(&Status::Active) {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        })
        .await
    }

    /// Destroys a context that is neither the main nor the active one. An id that names no
    /// live context is EINVAL, unless `missing_ok` asks for the WASIX v1 idempotent behaviour.
    pub(crate) fn destroy(&self, id: u64, missing_ok: bool) -> SysResult<()> {
        self.check()?;
        let mut state = lock(&self.state);
        if id == 0 || id == state.active {
            return Err(Errno::EINVAL.into());
        }
        if state.contexts.remove(&id).is_none() && !missing_ok {
            return Err(Errno::EINVAL.into());
        }
        Ok(())
    }
}

/// Whether the instance behind `env` can hand its store to a sibling context: only a shared
/// store ([`wasmer::Store::into_shared`]) runs several guest stacks, one slice at a time.
pub fn context_operations_supported<S: Send + Sync + 'static>(env: &ImportEnv<'_, S>) -> bool {
    cfg!(feature = "sys") && env.with(|env| env.shared().is_some())
}

pub(crate) fn group<S: Send + Sync + 'static>(env: &ImportEnv<'_, S>) -> SysResult<Arc<Shared>> {
    env.with(|env| {
        let data = env.data();
        let group = data.contexts.upgrade().ok_or(Errno::EOPNOTSUPP)?;
        // A borrowed vfork instance has no context environment until exec.
        if group.task != data.task {
            return Err(Errno::EOPNOTSUPP.into());
        }
        group.check()?;
        Ok(group)
    })
}

/// True before an environment exists, and only in its main context afterward.
/// The kernel checks this snapshot before allocating a copying-fork/vfork child.
pub fn process_fork_allowed<S: Send + Sync + 'static>(env: &ImportEnv<'_, S>) -> bool {
    env.with(|env| env.data().process_fork_allowed())
}

/// A native error remains attached to the exact logical call while later cleanup
/// awaits the Store. Cancellation may retire that call before its caller receives it.
pub(crate) struct PendingError {
    owner: Option<(std::sync::Weak<Shared>, u64)>,
    error: Option<(u64, RuntimeError)>,
}
impl PendingError {
    pub(crate) fn new(
        owner: Option<(std::sync::Weak<Shared>, u64)>,
        error: Option<&RuntimeError>,
    ) -> Self {
        let error = error.map(|error| {
            let order = owner
                .as_ref()
                .and_then(|(group, _)| group.upgrade())
                .map_or(0, |group| group.error_order());
            (order, error.clone())
        });
        Self { owner, error }
    }
}
impl Drop for PendingError {
    fn drop(&mut self) {
        if let Some((order, error)) = self.error.take()
            && let Some((group, id)) = &self.owner
            && let Some(group) = group.upgrade()
        {
            group.retired_error(*id, order, error);
        }
    }
}

struct Invocation {
    future: Option<LocalFuture<'static, Result<(), RuntimeError>>>,
    cpu: crate::cputime::CpuContext,
    asyncify: crate::asyncify::ContextState,
    system: bool,
}
impl Drop for Invocation {
    fn drop(&mut self) {
        let future = self.future.take();
        self.cpu.run(&mut self.system, || drop(future));
    }
}

#[derive(Debug, thiserror::Error)]
#[error("a context entry returned")]
pub(crate) struct Returned;

enum Next {
    Changed,
    Completed(u64, Result<(), RuntimeError>),
}

/// Owns each actual root outside ExecEnv. Canceled runner futures transfer these
/// exact owners to the existing finite cleanup scope, without erasing lifetimes.
struct Driver<S: Send + Sync + 'static> {
    group: Arc<Shared>,
    roots: BTreeMap<u64, Invocation>,
    env: FunctionEnv<ExecEnv<S>>,
    store: SharedStore,
    cpu: crate::cputime::CpuContext,
    installed: u64,
    cleanup: Arc<wlk_host::LoaderCleanup>,
    local_cleanup: Option<wlk_host::LocalCleanupRunner>,
    transferred: bool,
}
impl<S: Send + Sync + 'static> Driver<S> {
    /// Installs the context `id`. It is an error while the store is busy, and the installed
    /// context then stays as it is.
    async fn activate(&mut self, id: u64) -> Result<(), RuntimeError> {
        if self.installed == id {
            return Ok(());
        }
        let roots = &mut self.roots;
        let previous = self.installed;
        let installed = &mut self.installed;
        let retired = crate::asyncify::Outside {
            env: &self.env,
            store: &self.store,
        }
        .with(|env, _| {
            let mut retired = None;
            if let Some(asyncify) = &mut env.asyncify {
                let old = asyncify.take_context();
                if let Some(root) = roots.get_mut(&previous) {
                    root.asyncify = old;
                } else {
                    retired = Some(old);
                }
                asyncify.put_context(std::mem::take(&mut roots.get_mut(&id).unwrap().asyncify));
            }
            self.group.current.store(id, Ordering::Release);
            // Commit with the installed context before Store unlock can
            // invoke an arbitrary Waker or cleanup observer.
            *installed = id;
            retired
        })
        .await?;
        drop(retired);
        Ok(())
    }

    async fn retire(&mut self, id: u64) {
        // A root that cannot be activated is dropped as it is: its asyncify state is not put
        // back, which only matters to an instance that runs on.
        let activated = self.activate(id).await;
        crate::asyncify::report_skipped("the activation of a retired context", activated);
        drop(self.roots.remove(&id));
    }

    async fn drain(&mut self) {
        self.group.close();
        // Retire the active root before any sibling, in the order it was entered.
        if self.roots.contains_key(&self.installed) {
            self.retire(self.installed).await;
        }
        let ids = self.roots.keys().copied().collect::<Vec<_>>();
        for id in ids {
            self.retire(id).await;
        }
        let cleared = crate::asyncify::Outside {
            env: &self.env,
            store: &self.store,
        }
        .with(|env, _| {
            if env.contexts.ptr_eq(&Arc::downgrade(&self.group)) {
                env.contexts = Default::default();
            }
        })
        .await;
        crate::asyncify::report_skipped("the release of a context group", cleared);
    }
}
impl<S: Send + Sync + 'static> Drop for Driver<S> {
    fn drop(&mut self) {
        if self.roots.is_empty() {
            return;
        }
        // A transferred driver with no local runner was submitted once already. An executor
        // that discards that job ends the roots here, rather than being handed them again.
        // This is only right for an executor that is shutting down: the roots drop in map
        // order without `drain`, so the group is not closed, no root is activated to put
        // its asyncify state back, and `env.contexts` is not cleared. The engine resets the
        // stack of a suspended call that is dropped, which runs no guest code.
        if self.transferred && self.local_cleanup.is_none() {
            tracing::warn!(
                roots = self.roots.len(),
                "a discarded context driver dropped its roots without draining them"
            );
            return;
        }
        let mut pending = Self {
            group: self.group.clone(),
            roots: std::mem::take(&mut self.roots),
            env: self.env.clone(),
            store: self.store.clone(),
            cpu: self.cpu.clone(),
            installed: self.installed,
            cleanup: self.cleanup.clone(),
            local_cleanup: self.local_cleanup.clone(),
            transferred: true,
        };
        let unwinding = std::thread::panicking();
        let closing =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pending.group.close()));
        // Like AttachmentGuard: a waking callback may panic, but the exact owners
        // transfer before any caught failure escapes this destructor.
        let spawned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let future = Box::pin(async move {
                pending.drain().await;
            });
            match &self.local_cleanup {
                Some(local) if self.transferred => {
                    if let Err(future) = local.retain_existing(future) {
                        // Closed scopes cannot admit managed work. Preserve the
                        // existing trusted-host path for a late unmanaged owner.
                        self.cleanup.spawn(future);
                    }
                }
                Some(local) => local.spawn_with_fallback(future),
                None => self.cleanup.spawn(future),
            }
        }));
        let mut failures: Vec<_> = [closing, spawned]
            .into_iter()
            .filter_map(Result::err)
            .collect();
        if !failures.is_empty() {
            let first = failures.remove(0);
            for failure in failures {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(failure)));
            }
            if unwinding {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(first)));
            } else {
                std::panic::resume_unwind(first);
            }
        }
    }
}

/// Explicit switches select one retained root. Pending ordinary I/O never
/// implicitly activates a sibling. The no-JSPI browser lane stays unsupported.
pub(crate) async fn drive<S, G>(
    entry: &Entry<'_, S>,
    attachments: &mut Option<crate::instantiation::AttachmentGuard>,
    guest: G,
) -> Result<(), RuntimeError>
where
    S: Syscalls + Control + Send + Sync + 'static,
    G: Future<Output = Result<(), RuntimeError>> + 'static,
{
    let supported = entry
        .with_store(|env, store| {
            #[cfg(feature = "sys")]
            {
                store.engine().is_sys() && env.contexts_supported
            }
            #[cfg(not(feature = "sys"))]
            {
                let _ = (env, store);
                false
            }
        })
        .await?;
    if !supported {
        return guest.await;
    }
    let (group, cpu, cleanup) = entry
        .with_store(|env, _| {
            let group = Shared::new(env.task);
            env.contexts = Arc::downgrade(&group);
            (
                group,
                env.cpu.context(),
                env.cleanup.as_ref().expect("runner cleanup exists").clone(),
            )
        })
        .await?;
    // The guard keeps the group through settlement. A run with no custom binding has none
    // yet: a context that waits holds nothing of the store for one to settle.
    attachments
        .get_or_insert_with(|| {
            crate::instantiation::AttachmentGuard::new(
                None,
                &entry.store(),
                cleanup.clone(),
                Default::default(),
            )
        })
        .retain_contexts(group.clone());
    let mut driver = Driver {
        group,
        roots: BTreeMap::from([(
            0,
            Invocation {
                future: Some(Box::pin(guest)),
                cpu: cpu.clone(),
                asyncify: Default::default(),
                system: false,
            },
        )]),
        env: entry.cx().env.clone(),
        store: entry.store(),
        cpu,
        installed: 0,
        local_cleanup: crate::local_cleanup_runner(&entry.store(), cleanup.clone()),
        transferred: false,
        cleanup,
    };
    let result = loop {
        let (active, pending, live) = {
            let mut state = lock(&driver.group.state);
            (
                state.active,
                std::mem::take(&mut state.pending),
                state.contexts.keys().copied().collect::<Vec<_>>(),
            )
        };
        for (id, function) in pending {
            if live.contains(&id) {
                let env = driver.env.clone();
                let store = driver.store.clone();
                driver.roots.insert(
                    id,
                    Invocation {
                        future: Some(Box::pin(async move {
                            Entry::new(&env, &store)
                                .call_once(&function, &[])
                                .await
                                .map(drop)
                        })),
                        cpu: driver.cpu.clone(),
                        asyncify: Default::default(),
                        system: false,
                    },
                );
            }
        }
        let deleted = driver
            .roots
            .keys()
            .filter(|id| !live.contains(id))
            .copied()
            .collect::<Vec<_>>();
        for id in deleted {
            driver.retire(id).await;
        }
        if let Some((_, error)) = lock(&driver.group.state).original_error.take() {
            break Err(error);
        }
        if let Err(error) = driver.activate(active).await {
            break Err(error);
        }
        let next = poll_fn(|cx| {
            let root = driver
                .roots
                .get_mut(&active)
                .expect("active context has a root");
            let polled = driver.cpu.run(&mut root.system, || {
                root.future.as_mut().unwrap().as_mut().poll(cx)
            });
            if let Poll::Ready(result) = polled {
                return Poll::Ready(Next::Completed(active, result));
            }
            let state = lock(&driver.group.state);
            if state.active != active
                || !state.pending.is_empty()
                || driver
                    .roots
                    .keys()
                    .any(|id| !state.contexts.contains_key(id))
            {
                Poll::Ready(Next::Changed)
            } else {
                Poll::Pending
            }
        })
        .await;
        match next {
            Next::Changed => continue,
            Next::Completed(0, result) => break result,
            Next::Completed(_, Err(error)) => break Err(error),
            Next::Completed(_, Ok(())) => break Err(RuntimeError::user(Box::new(Returned))),
        }
    };
    // The attachment guard owns this group through physical settlement, even
    // when cancellation moves the driver's roots into finite cleanup.
    lock(&driver.group.state).terminal = Some(result);
    driver.drain().await;
    lock(&driver.group.state)
        .terminal
        .as_ref()
        .expect("terminal outcome retained")
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destroy_releases_a_suspended_context_once() {
        const EINVAL: Option<Errno> = Some(Errno::EINVAL);
        // (id, missing_ok, error): main and current always fail; an id naming no live context
        // fails unless the caller asks for the WASIX v1 idempotent release.
        let cases = [
            (0, true, EINVAL),
            (2, true, EINVAL),
            (1, false, None),
            (1, false, EINVAL),
            (1, true, None),
            (9, false, EINVAL),
        ];
        let group = Shared::new(TaskId(1));
        {
            let mut state = lock(&group.state);
            state.contexts.insert(1, Status::Suspended);
            state.contexts.insert(2, Status::Active);
            state.contexts.insert(0, Status::Suspended);
            state.active = 2;
            group.current.store(2, std::sync::atomic::Ordering::Release);
        }
        for (id, missing_ok, error) in cases {
            let result = group.destroy(id, missing_ok);
            assert_eq!(
                result,
                error.map_or(Ok(()), |e| Err(e.into())),
                "destroy({id}, {missing_ok})"
            );
        }
    }

    #[test]
    fn context_terminal_error_survives_an_outer_cooperative_failure() {
        let group = Shared::new(TaskId(1));
        lock(&group.state).terminal = Some(Err(RuntimeError::user(Box::new(crate::Exited(37)))));
        let error = group
            .resolve(Err(RuntimeError::new("outer loader work failed")))
            .unwrap_err();
        assert_eq!(error.downcast::<crate::Exited>().unwrap().0, 37);
        assert!(lock(&group.state).terminal.is_none());
    }
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    #[test]
    fn shutdown_drops_transferred_driver_once_after_host_panic_and_releases_store() {
        use crate::process::tests::Recorder;
        use std::{
            panic::{AssertUnwindSafe, catch_unwind},
            sync::atomic::{AtomicUsize, Ordering},
            task::{Context, Waker},
            time::Duration,
        };
        use wasmer::{FunctionType, Module, Store, Value};
        use wlk_host::{Executor, Host};

        struct ShutdownHost(AtomicUsize);
        impl Host for ShutdownHost {
            fn realtime(&self) -> Duration {
                Duration::ZERO
            }
            fn monotonic(&self) -> Duration {
                Duration::ZERO
            }
            fn sleep(&self, _: Duration) -> LocalFuture<'_, ()> {
                Box::pin(async {})
            }
            fn random(&self, _: &mut [u8]) {}
            fn executor(&self) -> &dyn Executor {
                self
            }
            fn report(&self, _: &str) {}
        }
        impl Executor for ShutdownHost {
            fn spawn_local(&self, future: LocalFuture<'static, ()>) {
                self.0.fetch_add(1, Ordering::SeqCst);
                // An executor shutting down can discard a newly queued job
                // synchronously. Dropping that owner must not submit it again.
                drop(future);
            }
            fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
                Box::pin(async move { work() })
            }
        }
        struct Dropped(Arc<AtomicUsize>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let host = Arc::new(ShutdownHost(AtomicUsize::new(0)));
        let cleanup = crate::cleanup::RunCleanup::from(wlk_host::LoaderCleanup::new(host.clone()));
        let store = Store::default();
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
            (import "wasixv2" "exit_group" (func (param i32)))
            (memory (export "memory") 1)
            (func (export "_start")))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let mut ready = futures::executor::block_on(crate::instantiate(
            store,
            &module,
            Arc::new(Recorder::default()),
            TaskId(1),
            host.clone(),
            Arc::new(crate::Abis::wasixv2()),
            cleanup.clone(),
            None,
        ))
        .unwrap();
        let mut store = ready.store.take().unwrap();
        let cpu = ready.env.as_mut(&mut store).cpu.context();
        let dropped = Arc::new(AtomicUsize::new(0));
        let pending = Function::new_async(&mut store, &ready.env, FunctionType::new([], []), {
            let dropped = dropped.clone();
            async move |_: &mut wasmer::AsyncEnv<ExecEnv<Recorder>>, _: &[Value]| {
                let body = Dropped(dropped.clone());
                let mut first = true;
                poll_fn(move |_| {
                    let _ = &body;
                    if std::mem::take(&mut first) {
                        return Poll::Pending;
                    }
                    panic!("host future poll proof");
                    #[allow(unreachable_code)]
                    Poll::Ready(Ok::<Vec<Value>, RuntimeError>(vec![]))
                })
                .await
            }
        });
        let fresh = Function::new_typed(&mut store, || -> i32 { 42 });
        let store = store.into_shared();
        let mut invocation_store = store.clone();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let mut driver = Driver {
                group: Shared::new(TaskId(1)),
                roots: BTreeMap::from([(
                    0,
                    Invocation {
                        future: Some(Box::pin(async move {
                            pending
                                .call_async(&mut invocation_store, &[])
                                .await
                                .map(drop)
                        })),
                        cpu: cpu.clone(),
                        asyncify: Default::default(),
                        system: false,
                    },
                )]),
                env: ready.env.clone(),
                store: store.clone(),
                cpu,
                installed: 0,
                cleanup: cleanup.shared().clone(),
                local_cleanup: crate::local_cleanup_runner(&store, cleanup.shared().clone()),
                transferred: false,
            };
            let root = driver.roots.get_mut(&0).unwrap();
            let mut cx = Context::from_waker(Waker::noop());
            assert!(
                root.future
                    .as_mut()
                    .unwrap()
                    .as_mut()
                    .poll(&mut cx)
                    .is_pending()
            );
            root.future.as_mut().unwrap().as_mut().poll(&mut cx)
        }))
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"host future poll proof")
        );
        assert_eq!(host.0.load(Ordering::SeqCst), 1);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        let result =
            futures::executor::block_on(fresh.call_async(&mut store.clone(), &[])).unwrap();
        assert_eq!(result.as_ref(), &[Value::I32(42)]);
        store.try_with(|_| ()).expect("the store is free again");
        futures::executor::block_on(cleanup.run(async {}));
        assert!(!cleanup.is_open());
    }
    #[cfg(feature = "native-invocation")]
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    #[test]
    fn activation_unlock_panic_preserves_non_main_asyncify_and_retirement_order() {
        use crate::process::tests::{NoThreads, Recorder};
        use std::panic::{AssertUnwindSafe, catch_unwind};
        use wasmer::{Module, Store};
        let host = Arc::new(NoThreads);
        let cleanup = crate::cleanup::RunCleanup::from(wlk_host::LoaderCleanup::new(host.clone()));
        let store = Store::default();
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
            (import "wasixv2" "exit_group" (func (param i32)))
            (memory (export "memory") 17)
            (global (export "__stack_pointer") (mut i32) (i32.const 1024))
            (func (export "asyncify_start_unwind") (param i32))
            (func (export "asyncify_stop_unwind"))
            (func (export "asyncify_start_rewind") (param i32))
            (func (export "asyncify_stop_rewind"))
            (func (export "_start")))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let mut ready = futures::executor::block_on(crate::instantiate(
            store,
            &module,
            Arc::new(Recorder::default()),
            TaskId(1),
            host,
            Arc::new(crate::Abis::wasixv2()),
            cleanup.clone(),
            None,
        ))
        .unwrap();
        let mut store = ready.store.take().unwrap();
        let group = Shared::new(TaskId(1));
        let data = ready.env.as_mut(&mut store);
        data.contexts = Arc::downgrade(&group);
        data.asyncify
            .as_mut()
            .unwrap()
            .put_context(crate::asyncify::ContextState::with_test_depth(17));
        let cpu = data.cpu.context();
        let store = store.into_shared();
        let owner = wasmer::sys::native_cleanup_owner(&store).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        struct OnDrop {
            env: FunctionEnv<ExecEnv<Recorder>>,
            store: SharedStore,
            events: Arc<Mutex<Vec<(u64, u32)>>>,
            id: u64,
        }
        impl Drop for OnDrop {
            fn drop(&mut self) {
                let mut acquire = Box::pin(self.store.write_lock());
                let mut write = match acquire
                    .as_mut()
                    .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                {
                    Poll::Ready(write) => write,
                    Poll::Pending => {
                        panic!("retirement must own the released Store before root destruction")
                    }
                };
                drop(acquire);
                let mut env = self.env.clone().into_mut(&mut write);
                let depth = env
                    .data_and_store_mut()
                    .0
                    .asyncify
                    .as_ref()
                    .unwrap()
                    .test_depth();
                lock(&self.events).push((self.id, depth));
            }
        }
        let root = |id, depth| {
            let probe = OnDrop {
                env: ready.env.clone(),
                store: store.store(),
                events: events.clone(),
                id,
            };
            Invocation {
                future: Some(Box::pin(async move {
                    let _probe = probe;
                    std::future::pending().await
                })),
                cpu: cpu.clone(),
                asyncify: crate::asyncify::ContextState::with_test_depth(depth),
                system: false,
            }
        };
        let mut driver = Driver {
            group: group.clone(),
            roots: BTreeMap::from([(0, root(0, 0)), (1, root(1, 29))]),
            env: ready.env.clone(),
            store: store.store(),
            cpu: cpu.clone(),
            installed: 0,
            cleanup: cleanup.shared().clone(),
            local_cleanup: crate::local_cleanup_runner(&store, cleanup.shared().clone()),
            transferred: true,
        };
        let notified_group = group.clone();
        owner
            .retain(Box::pin(poll_fn(move |_| {
                if notified_group.current() == 1 {
                    panic!("activation unlock proof");
                }
                Poll::Pending
            })))
            .unwrap_or_else(|_| panic!("test cleanup admission was refused"));
        let panic = catch_unwind(AssertUnwindSafe(|| {
            futures::executor::block_on(driver.activate(1))
        }))
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"activation unlock proof")
        );
        assert_eq!(
            driver.installed, 1,
            "ownership commits before the unlock notification"
        );
        assert_eq!(group.current(), 1);
        futures::executor::block_on(driver.activate(1));
        {
            let mut write = futures::executor::block_on(store.write_lock());
            let mut env = ready.env.clone().into_mut(&mut write);
            assert_eq!(
                env.data_and_store_mut()
                    .0
                    .asyncify
                    .as_ref()
                    .unwrap()
                    .test_depth(),
                29
            );
        }
        futures::executor::block_on(driver.drain());
        assert_eq!(*lock(&events), [(1, 29), (0, 17)]);
        futures::executor::block_on(cleanup.run(async {}));
        assert!(!cleanup.is_open());
    }
}
