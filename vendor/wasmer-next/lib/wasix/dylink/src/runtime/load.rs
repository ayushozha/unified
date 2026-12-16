use super::*;

pub(super) struct Coordinator<S: Syscalls + Control + Send + Sync + 'static> {
    pub(super) transaction: Option<LoaderTransaction>,
    pub(super) cleanup: Option<LocalFuture<'static, Result<()>>>,
    pub(super) root: Arc<Root>,
    pub(super) local: Arc<Mutex<Local>>,
    pub(super) env: FunctionEnv<ExecEnv<S>>,
    pub(super) store: SharedStore,
    pub(super) syscalls: Arc<S>,
    pub(super) cleanup_scope: Arc<wlk_host::LoaderCleanup>,
    pub(super) local_cleanup: Option<wlk_host::LocalCleanupRunner>,
    pub(super) task: TaskId,
}
impl<S: Syscalls + Control + Send + Sync + 'static> Coordinator<S> {
    pub(super) async fn abort(mut self) -> Result<()> {
        drop(self.transaction.take());
        self.cleanup = Some(Box::pin(cleanup(
            self.root.clone(),
            self.local.clone(),
            self.store.clone(),
            self.syscalls.clone(),
            self.task,
        )));
        let result = await_cleanup(&mut self.cleanup).await;
        if result.is_err() {
            let _ = self.syscalls.loader_fatal(self.root.gate()?);
        }
        result
    }
}
// Keep the pinned operation in its cancellation owner until it completes. In particular,
// a consumed reservation's suspended release future must continue, not be recreated.
async fn await_cleanup(pending: &mut Option<LocalFuture<'static, Result<()>>>) -> Result<()> {
    let result = pending
        .as_mut()
        .ok_or_else(|| failure("missing cleanup"))?
        .await;
    *pending = None;
    result
}

// A closed admission can reopen by Drop. Once activated, every path needs the
// Coordinator's rollback obligation, so no preparation await/error may follow it.
pub(super) async fn activate_prepared<T>(
    prepared: impl std::future::Future<Output = std::result::Result<T, Errno>>,
    activate: impl FnOnce() -> std::result::Result<LoaderTransaction, Errno>,
) -> std::result::Result<(T, LoaderTransaction), Errno> {
    let prepared = prepared.await?;
    let transaction = activate()?;
    Ok((prepared, transaction))
}
impl<S: Syscalls + Control + Send + Sync + 'static> Drop for Coordinator<S> {
    fn drop(&mut self) {
        let active = self.transaction.is_some();
        drop(self.transaction.take());
        let pending = self.cleanup.take().or_else(|| {
            active.then(|| {
                Box::pin(cleanup(
                    self.root.clone(),
                    self.local.clone(),
                    self.store.clone(),
                    self.syscalls.clone(),
                    self.task,
                )) as LocalFuture<'static, Result<()>>
            })
        });
        if let Some(pending) = pending {
            let root = self.root.clone();
            let syscalls = self.syscalls.clone();
            let env = self.env.clone();
            let future = Box::pin(async move {
                let _keep_env = env;
                if let Err(error) = pending.await {
                    let _ = syscalls.loader_fatal(root.gate().unwrap());
                    tracing::error!(mm=root.gate().map(|gate|gate.mm()).unwrap_or(0),%error,"loader cleanup failed");
                }
            });
            match &self.local_cleanup {
                Some(local) => local.spawn(future),
                None => self.cleanup_scope.spawn(future),
            }
        }
    }
}
pub(super) async fn cleanup<S: wlk_syscalls::LoaderControl + Send + Sync + 'static>(
    root: Arc<Root>,
    local: Arc<Mutex<Local>>,
    store: SharedStore,
    syscalls: Arc<S>,
    task: TaskId,
) -> Result<()> {
    let gate = root.gate()?.clone();
    let work = lock(&root.state).work.clone();
    let committed = work
        .as_ref()
        .is_some_and(|work| work.committed.load(Ordering::Acquire));
    let stage = slice(&store, |store| {
        let mut local = lock(&local);
        Ok::<_, RuntimeError>(if committed {
            if let Some(mut stage) = local.stage.take() {
                local.leases.extend(std::mem::take(&mut stage.leases));
                for module in stage.modules.into_values() {
                    local.instances.push(module.publish()?);
                }
                local.closure_pools.extend(stage.closure_pools);
                if let Some(slots) = stage.closure_slots.take() {
                    local.closure_slots = slots;
                }
                local.forwarders.extend(stage.forwarders);
                local.tls = stage.tls;
                local.lazy_targets = stage.lazy_targets;
                local.main_tls.append(&mut stage.main_tls);
                local.leases.extend(stage.leases);
            }
            None
        } else {
            let table = local.table.clone();
            if let Some(stage) = &mut local.stage {
                stage.rollback(store, &table)?;
            }
            local.stage.take()
        })
    })??;
    if let Some(stage) = stage {
        for lease in stage.leases {
            lease.release().await;
        }
    }
    if let Some(command) = gate.command(task) {
        gate.acknowledge(task, command).map_err(failure)?;
    }
    if let Some(transaction) = gate.recover(task) {
        transaction.wait_ready().await;
        if let Some(work) = work {
            let leases = std::mem::take(&mut *lock(&work.leases));
            if committed {
                lock(&root.state).leases.extend(leases);
            } else {
                for lease in leases {
                    lease.release().await;
                }
            }
        }
        lock(&root.state).work = None;
        transaction.finish().map_err(failure)?;
    } else {
        let _ = syscalls.loader_sleep(task, &gate, LoaderWait::Idle).await;
    }
    Ok(())
}
impl<S: Syscalls + Control + Send + Sync + 'static> StoreImage<S> {
    /// True when a round held this task.
    pub(super) async fn service(&self, cx: &Context<'_, S>) -> Result<bool> {
        // A detached frame may still finish its original exit/exec future. It
        // needs no more loader mutations and must retain that existing outcome.
        if self.retired.load(Ordering::Acquire) || self.root.retired.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.servicing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| failure("reentrant loader service"))?;
        let _servicing = Servicing(&self.servicing);
        let (syscalls, task) = cx
            .with(|data, _| (data.syscalls().clone(), data.task()))
            .await?;
        let gate = self.root.gate()?.clone();
        // exec/exit can detach this old store before its final complete(). Never wait
        // on old-mm work or allocate against the same task id's replacement image.
        if !syscalls
            .loader_gate(task)
            .is_some_and(|current| Arc::ptr_eq(&current, &gate))
        {
            return Ok(false);
        }
        let mut held = false;
        while gate.busy() {
            if !gate.participants().contains(&task) {
                return Ok(held);
            }
            held = true;
            if let Some(command) = gate.command(task) {
                self.command(cx, task, command).await?;
            }
            if gate.busy() {
                syscalls
                    .loader_sleep(
                        task,
                        &gate,
                        LoaderWait::Command {
                            task,
                            previous: None,
                        },
                    )
                    .await
                    .map_err(failure)?;
            }
        }
        Ok(held)
    }
    pub(super) async fn finish_phase(
        &self,
        cx: &Context<'_, S>,
        coordinator: &Coordinator<S>,
    ) -> Result<()> {
        let transaction = coordinator.transaction.as_ref().unwrap();
        let gate = transaction.gate();
        if let Some(command) = gate.command(coordinator.task) {
            self.command(cx, coordinator.task, command).await?;
        }
        coordinator
            .syscalls
            .loader_sleep(
                coordinator.task,
                gate,
                LoaderWait::Acknowledged {
                    epoch: transaction.epoch(),
                },
            )
            .await
            .map_err(failure)
    }
    /// `dl-open`; every failure writes `err` ([`reported`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn open(
        &self,
        env: &ImportEnv<'_, S>,
        caller: &Caller<'_>,
        file: Cstr,
        flags: DlFlags,
        search: Cstr,
        caller_addr: u32,
        handle: DlHandlePtr,
        err: UserSliceMut,
        unwind: Option<&wasix_exec::GuestUnwind>,
    ) -> SysResult<i32> {
        let result = self
            .try_open(
                env,
                caller,
                file,
                flags,
                search,
                caller_addr,
                handle,
                err,
                unwind,
            )
            .await;
        reported(caller, err, result).await
    }
    #[allow(clippy::too_many_arguments)]
    async fn try_open(
        &self,
        env: &ImportEnv<'_, S>,
        caller: &Caller<'_>,
        file: Cstr,
        flags: DlFlags,
        search: Cstr,
        caller_addr: u32,
        handle: DlHandlePtr,
        err: UserSliceMut,
        unwind: Option<&wasix_exec::GuestUnwind>,
    ) -> SysResult<i32> {
        self.ensure_live().map_err(|_| Errno::ESTALE)?;
        if self.root.policy.host_constructors() && unwind.is_none() {
            return Err(Errno::EOPNOTSUPP.into());
        }
        // Every defined `dl-flags` bit is supported, so unknown bits and a missing binding mode
        // are invalid; only a caller address the host cannot attribute is unsupported.
        let known = DlFlags::MEMBERS
            .iter()
            .fold(0, |known, (_, flag)| known | flag.bits());
        if flags.bits() & !known != 0 || !flags.intersects(DlFlags::RTLD_NOW | DlFlags::RTLD_LAZY) {
            return report(caller, err, "invalid mode", Errno::EINVAL).await;
        }
        if caller_addr != 0 {
            return report(
                caller,
                err,
                "caller-sensitive loading unsupported",
                Errno::EOPNOTSUPP,
            )
            .await;
        }
        let gate = self.root.gate().map_err(|_| Errno::EOPNOTSUPP)?.clone();
        let current_gate = env.with(|env| env.data().syscalls().loader_gate(caller.task()));
        if !current_gate.is_some_and(|current| Arc::ptr_eq(&current, &gate)) {
            return Err(Errno::ESTALE.into());
        }
        if gate.busy() {
            self.service(&Context::Import(env))
                .await
                .map_err(|_| Errno::EINTR)?;
            return Err(wlk_syscalls::SysErr::RestartNoIntr);
        }
        let name = if file.addr() == 0 {
            Vec::new()
        } else {
            read_cstr(caller.memory(), file, 4096)
                .await
                .map_err(cstr_errno)?
        };
        // NULL is no search path.
        let search = if search.addr() == 0 {
            None
        } else {
            Some(
                read_cstr(caller.memory(), search, 65536)
                    .await
                    .map_err(cstr_errno)?,
            )
        };
        let old = self.root.graph();
        let (mut graph, requested) = match collect(
            env,
            caller,
            &old,
            &name,
            search.as_deref(),
            flags,
            &self.root,
        )
        .await
        {
            Ok(value) => value,
            Err(error) => {
                if !env
                    .with(|env| env.data().syscalls().loader_gate(caller.task()))
                    .is_some_and(|current| Arc::ptr_eq(&current, &gate))
                {
                    return Err(Errno::ESTALE.into());
                }
                return report(caller, err, &error.to_string(), Errno::ENOEXEC).await;
            }
        };
        let closing = match gate.close(caller.task()) {
            Ok(closing) => closing,
            Err(Errno::EAGAIN) => return Err(wlk_syscalls::SysErr::RestartNoIntr),
            Err(error) => return Err(error.into()),
        };
        let syscalls = env.with(|env| env.data().syscalls().clone());
        syscalls
            .loader_sleep(caller.task(), &gate, LoaderWait::Drained)
            .await?;
        if !Arc::ptr_eq(&old, &self.root.graph()) {
            return Err(wlk_syscalls::SysErr::RestartNoIntr);
        }
        // Drain first, then seal admission against concurrent reflection, before any new
        // module's active elements/start/constructors can write the shared table.
        if let Err(error) = self.root.admit_table_analysis(&graph) {
            return report(caller, err, &error.to_string(), Errno::ENOEXEC).await;
        }
        let ((cleanup_scope, store), transaction) = activate_prepared(
            async {
                // The coordinator's cleanup outlives this import: it needs the shared store.
                env.with(|env| {
                    Ok((
                        env.data().loader_cleanup().cloned().ok_or(Errno::ENOSYS)?,
                        env.shared().ok_or(Errno::ENOSYS)?,
                    ))
                })
            },
            || syscalls.loader_activate(caller.task(), closing),
        )
        .await?;
        let mut coordinator = Coordinator {
            local_cleanup: wasix_exec::local_cleanup_runner(&store, cleanup_scope.clone()),
            transaction: Some(transaction),
            cleanup: None,
            root: self.root.clone(),
            local: self.local.clone(),
            env: env.with(|env| env.as_ref()),
            store,
            syscalls: syscalls.clone(),
            cleanup_scope,
            task: caller.task(),
        };
        let work = Arc::new(Work {
            publication: Mutex::new(None),
            previous: old.libraries.len(),
            first: caller.task(),
            leases: Mutex::new(Vec::new()),
            committed: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        lock(&self.root.state).work = Some(work.clone());
        let mut constructors = Vec::new();
        // The handle is written inside the round; a fault there aborts it as `EFAULT`.
        let mut handle_fault = false;
        let result = async {
            self.finish_phase(&Context::Import(env), &coordinator)
                .await?;
            for lib in &mut graph.libraries[work.previous..] {
                let info = lib.metadata.memory_info();
                let lease = syscalls
                    .loader_reserve(caller, info.memory_size, 1u32 << info.memory_alignment)
                    .await
                    .map_err(failure)?;
                lib.base = lease.address();
                lock(&work.leases).push(lease);
            }
            let (engine, loader, host) = Context::Import(env)
                .with(|data, store| {
                    (
                        store.engine().clone(),
                        data.loader().clone(),
                        data.host().clone(),
                    )
                })
                .await?;
            self.root
                .prepare_code(host.as_ref(), loader.as_ref(), &engine, &mut graph)
                .await?;
            let graph = Arc::new(graph);
            let mut references = lock(&self.root.state).references.clone();
            let count = references.entry(requested).or_default();
            *count = count
                .checked_add(1)
                .ok_or_else(|| failure("loader reference overflow"))?;
            let mut ctors = lock(&self.root.state).ctors.clone();
            for &index in &graph.initialization {
                if index >= work.previous {
                    let slot = if let Some(export) = graph.libraries[index]
                        .metadata
                        .exports()
                        .get("__wasm_call_ctors")
                    {
                        *graph.libraries[index]
                            .slots
                            .get(&export.index)
                            .ok_or_else(|| failure("constructor has no slot"))?
                    } else {
                        0
                    };
                    if self.root.policy.host_constructors() {
                        constructors.push(slot);
                    } else {
                        ctors.push_back(slot);
                    }
                }
            }
            *lock(&work.publication) = Some(Publication {
                graph,
                references,
                ctors,
            });
            for phase in [LoaderPhase::Prepare, LoaderPhase::Apply] {
                coordinator
                    .transaction
                    .as_ref()
                    .unwrap()
                    .advance(phase)
                    .map_err(failure)?;
                self.finish_phase(&Context::Import(env), &coordinator)
                    .await?;
                if let Some(error) = lock(&work.error).clone() {
                    return Err(failure(error));
                }
            }
            // User copy is the last recoverable operation. No guest runs while it completes;
            // all following state swaps/phase transition have been prepared and cannot allocate.
            let publication = lock(&work.publication)
                .take()
                .ok_or_else(|| failure("missing publication"))?;
            lock(&self.root.state)
                .leases
                .try_reserve(lock(&work.leases).len())
                .map_err(failure)?;
            write_value(caller.memory(), handle, &DlHandle(requested as u32 + 1))
                .await
                .map_err(|error| {
                    handle_fault = true;
                    failure(error)
                })?;
            {
                let mut state = lock(&self.root.state);
                state.graph = publication.graph;
                state.references = publication.references;
                state.ctors = publication.ctors;
                work.committed.store(true, Ordering::Release);
            }
            if let Err(error) = coordinator
                .transaction
                .as_ref()
                .unwrap()
                .advance(LoaderPhase::Publish)
            {
                let _ = syscalls.loader_fatal(&gate);
                return Err(failure(error));
            }
            self.finish_phase(&Context::Import(env), &coordinator)
                .await?;
            lock(&self.root.state)
                .leases
                .extend(std::mem::take(&mut *lock(&work.leases)));
            lock(&self.root.state).work = None;
            coordinator
                .transaction
                .take()
                .unwrap()
                .finish()
                .map_err(failure)?;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                if let Err(error) = self
                    .call_constructors(&Context::Import(env), &constructors)
                    .await
                {
                    return unwind
                        .expect("host constructors require import error custody")
                        .raise(error);
                }
                Ok(0)
            }
            Err(error) => {
                let committed = work.committed.load(Ordering::Acquire);
                if committed {
                    let _ = syscalls.loader_fatal(&gate);
                    drop(coordinator);
                    return Err(Errno::EIO.into());
                }
                coordinator.abort().await.map_err(|_| Errno::EIO)?;
                if handle_fault {
                    return report(caller, err, "cannot write the handle", Errno::EFAULT).await;
                }
                report(caller, err, &error.to_string(), Errno::ENOEXEC).await
            }
        }
    }
    /// `dl-sym`, before the `err` rule is applied to its failures ([`reported`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn lookup(
        &self,
        env: &ImportEnv<'_, S>,
        caller: &Caller<'_>,
        handle: DlHandle,
        symbol: Cstr,
        caller_addr: u32,
        addr: UptrPtr,
        err: UserSliceMut,
    ) -> SysResult<i32> {
        self.ensure_live().map_err(|_| Errno::ESTALE)?;
        if caller_addr != 0 {
            return report(
                caller,
                err,
                "caller-sensitive lookup unsupported",
                Errno::EOPNOTSUPP,
            )
            .await;
        }
        let resident = self.root.policy.resident_handles();
        // `RTLD_NEXT` searches after the caller's module, which needs `caller-addr`.
        if !resident && handle.0 == DlSpecialHandle::WASIXV2_DL_NEXT.0 {
            return report(caller, err, "RTLD_NEXT unsupported", Errno::EOPNOTSUPP).await;
        }
        // `RTLD_DEFAULT` is the global scope, which the main program's handle searches.
        let handle = if !resident && handle.0 == DlSpecialHandle::WASIXV2_DL_DEFAULT.0 {
            DlHandle(DlSpecialHandle::WASIXV2_DL_MAIN.0)
        } else {
            handle
        };
        let gate = self.root.gate().map_err(|_| Errno::EOPNOTSUPP)?;
        if !env
            .with(|env| env.data().syscalls().loader_gate(caller.task()))
            .is_some_and(|current| Arc::ptr_eq(&current, gate))
        {
            return Err(Errno::ESTALE.into());
        }
        let _admission = match gate.admit() {
            Ok(value) => value,
            Err(_) => {
                self.service(&Context::Import(env))
                    .await
                    .map_err(|_| Errno::EINTR)?;
                return Err(wlk_syscalls::SysErr::RestartNoIntr);
            }
        };
        let name = read_cstr(caller.memory(), symbol, 4096)
            .await
            .map_err(cstr_errno)?;
        let Ok(name) = std::str::from_utf8(&name) else {
            return report(caller, err, "symbol name is not UTF-8", Errno::EINVAL).await;
        };
        let graph = self.root.graph();
        let native_index = handle.0.checked_sub(1).map(|index| index as usize);
        let native_scope = native_index
            .filter(|index| *index < graph.libraries.len())
            .map(|index| {
                let mut scope = if index == 0 {
                    graph.global.clone()
                } else {
                    Vec::new()
                };
                for dependency in graph.scope(index) {
                    if !scope.contains(&dependency) {
                        scope.push(dependency);
                    }
                }
                scope
            })
            .unwrap_or_default();
        let Some(scope) = self
            .root
            .policy
            .scope(handle.0, graph.libraries.len(), native_scope)
        else {
            return report(caller, err, "invalid library handle", Errno::EINVAL).await;
        };
        // The main program (and so `RTLD_DEFAULT`) is always a valid scope; any other native
        // handle is valid while a `dl-open` that returned it has not been closed.
        if scope.iter().any(|index| *index >= graph.libraries.len())
            || !resident
                && native_index.is_none_or(|index| {
                    index != 0
                        && lock(&self.root.state)
                            .references
                            .get(&index)
                            .copied()
                            .unwrap_or(0)
                            == 0
                })
        {
            return report(caller, err, "invalid library handle", Errno::EINVAL).await;
        }
        let address = Context::Import(env)
            .with_store(|store| lock(&self.local).symbol_in_scope(store, &graph, &scope, name))
            .await
            .and_then(|address| address);
        match address {
            Ok(value) => {
                write_value(caller.memory(), addr, &value)
                    .await
                    .map_err(|_| Errno::EFAULT)?;
                Ok(0)
            }
            Err(error) => report(caller, err, &error.to_string(), Errno::ENOENT).await,
        }
    }
}
pub(super) async fn report(
    caller: &Caller<'_>,
    buffer: UserSliceMut,
    message: &str,
    errno: Errno,
) -> SysResult<i32> {
    wasix_exec::abi::dl_error(caller, buffer, message, errno).await
}

/// The result of a `dl-open` or `dl-sym`, with the `err` rule applied to an errno its work
/// returned without a message. A restart reruns the call and an unwind ends it, so neither
/// writes `err`; a failure that already went through [`report`] is final, and an `EFAULT` on
/// `err` itself stays `EFAULT`.
pub(super) async fn reported(
    caller: &Caller<'_>,
    buffer: UserSliceMut,
    result: SysResult<i32>,
) -> SysResult<i32> {
    match result {
        Err(wlk_syscalls::SysErr::Errno(errno)) => {
            report(caller, buffer, errno_message(errno), errno).await
        }
        result => result,
    }
}

/// The `err` message of a loader failure that has none of its own.
fn errno_message(errno: Errno) -> &'static str {
    match errno {
        Errno::ESTALE => "the loader was replaced by exec",
        Errno::EOPNOTSUPP => "no dynamic loader for this program",
        Errno::ENAMETOOLONG => "name too long",
        Errno::EFAULT => "bad address",
        Errno::EINVAL => "invalid argument",
        Errno::EINTR => "interrupted",
        Errno::EIO => "dynamic loader failure",
        Errno::ENOSYS => "dynamic loading unavailable",
        _ => "dynamic loading failed",
    }
}
pub(super) async fn read<S: wlk_syscalls::LoaderControl>(
    syscalls: &S,
    caller: &Caller<'_>,
    name: &[u8],
    search: Option<&[u8]>,
    runtime: &[String],
    origin: &[u8],
    policy: &dyn LoadPolicy,
) -> Result<(wlk_syscalls::LibraryImage, Vec<u8>)> {
    let paths = policy
        .paths(name, search, runtime, origin)
        .map_err(failure)?;
    let mut last = None;
    for path in paths {
        match syscalls.loader_read(caller, &path).await {
            Ok(image) => {
                let origin = image
                    .path
                    .clone()
                    .or_else(|| path.starts_with(b"/").then_some(path))
                    .unwrap_or_default();
                return Ok((image, origin));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(failure(format!("cannot open library: {last:?}")))
}
async fn collect<S: Syscalls + Control + Send + Sync + 'static>(
    env: &ImportEnv<'_, S>,
    caller: &Caller<'_>,
    old: &Graph,
    name: &[u8],
    search: Option<&[u8]>,
    flags: DlFlags,
    root: &Root,
) -> Result<(Graph, usize)> {
    let policy = root.policy.as_ref();
    let (syscalls, engine) = Context::Import(env)
        .with(|data, store| (data.syscalls().clone(), store.engine().id()))
        .await?;
    let mut graph = old.clone();
    if name.is_empty() {
        return Ok((graph, 0));
    }
    if policy.reuse_by_name()
        && let Some(index) = graph.libraries.iter().position(|lib| lib.request == name)
    {
        return Ok((graph, index));
    }
    let (image, path) = read(
        &*syscalls,
        caller,
        name,
        search,
        policy.open_runtime(old.libraries[0].metadata.runtime_path()),
        &old.libraries[0].path,
        policy,
    )
    .await?;
    let mut requested = if let Some(index) = graph
        .libraries
        .iter()
        .position(|lib| !policy.reuse_by_name() && lib.identity == Some(image.identity))
    {
        index
    } else {
        if flags.contains(DlFlags::RTLD_NOLOAD) {
            return Err(failure("RTLD_NOLOAD library is not loaded"));
        }
        let library = root.open_library(image, path, name, engine)?;
        graph.libraries.push(library);
        graph.libraries.len() - 1
    };
    let mut queue = VecDeque::from([requested]);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(index) = queue.pop_front() {
        if !seen.insert(index) || index < old.libraries.len() {
            continue;
        }
        let needed = graph.libraries[index].metadata.needed().to_vec();
        let runtime = graph.libraries[index].metadata.runtime_path().to_vec();
        let origin = graph.libraries[index].path.clone();
        for name in needed {
            if policy.reuse_by_name()
                && let Some(dependency) = graph
                    .libraries
                    .iter()
                    .position(|lib| lib.request == name.as_bytes())
            {
                graph.libraries[index].dependencies.push(dependency);
                queue.push_back(dependency);
                continue;
            }
            let (image, path) = read(
                &*syscalls,
                caller,
                name.as_bytes(),
                search,
                &runtime,
                &origin,
                policy,
            )
            .await?;
            let dependency = if let Some(index) = graph
                .libraries
                .iter()
                .position(|lib| !policy.reuse_by_name() && lib.identity == Some(image.identity))
            {
                index
            } else {
                let library = root.open_library(image, path, name.as_bytes(), engine)?;
                graph.libraries.push(library);
                graph.libraries.len() - 1
            };
            graph.libraries[index].dependencies.push(dependency);
            queue.push_back(dependency);
        }
    }
    if policy.dependency_first_handles() {
        requested = graph.dependencies_first(old.libraries.len())[requested];
    }
    if flags.contains(DlFlags::RTLD_GLOBAL) {
        for index in graph.scope(requested) {
            if !graph.global.contains(&index) {
                graph.global.push(index);
            }
        }
    }
    for index in old.libraries.len()..graph.libraries.len() {
        let info = graph.libraries[index].metadata.memory_info();
        graph.cursor = align(graph.cursor, 1u32 << info.table_alignment)?;
        graph.libraries[index].table = graph.cursor;
        graph.cursor = graph
            .cursor
            .checked_add(info.table_size)
            .ok_or_else(|| failure("table overflow"))?;
        graph.assign_slots(index)?;
    }
    if flags.contains(DlFlags::RTLD_NOW) {
        graph.seal(requested, old.libraries.len())?;
    } else {
        graph.seal_lazy(requested, old.libraries.len())?;
    }
    Ok((graph, requested))
}

/// A loader string the guest passed: over its documented limit, or unreadable.
pub(super) fn cstr_errno(error: wlk_syscalls::CstrError) -> Errno {
    match error {
        wlk_syscalls::CstrError::TooLong => Errno::ENAMETOOLONG,
        wlk_syscalls::CstrError::Fault => Errno::EFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        sync::atomic::AtomicUsize,
        task::{Context, Poll, Waker},
    };

    #[test]
    fn canceled_or_failed_preparation_never_strands_an_activated_round() {
        for failure in [false, true] {
            let gate = LoaderGate::new(93);
            drop(gate.bind(TaskId(1)).unwrap());
            let closing = gate.close(TaskId(1)).unwrap();
            let prepared: LocalFuture<'static, std::result::Result<(), Errno>> = if failure {
                Box::pin(std::future::ready(Err(Errno::ENOSYS)))
            } else {
                Box::pin(std::future::pending())
            };
            let mut operation = Box::pin(activate_prepared(prepared, || {
                closing.activate(&[TaskId(1)])
            }));
            let polled = operation
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()));
            if failure {
                assert!(matches!(polled, Poll::Ready(Err(Errno::ENOSYS))));
            } else {
                assert!(polled.is_pending());
            }
            drop(operation);
            assert!(
                !gate.busy(),
                "no coordinator exists to recover a prematurely activated round"
            );
        }
    }

    #[test]
    fn canceled_abort_keeps_the_same_suspended_release_for_drop_transfer() {
        let started = Arc::new(AtomicUsize::new(0));
        let ready = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let mut pending: Option<LocalFuture<'static, Result<()>>> = Some(Box::pin({
            let (started, ready, completed) = (started.clone(), ready.clone(), completed.clone());
            async move {
                started.fetch_add(1, Ordering::Relaxed);
                std::future::poll_fn(|_| {
                    if ready.load(Ordering::Acquire) {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
                completed.store(true, Ordering::Release);
                Ok(())
            }
        }));
        let mut cx = Context::from_waker(Waker::noop());
        let mut abort = Box::pin(await_cleanup(&mut pending));
        assert!(abort.as_mut().poll(&mut cx).is_pending());
        drop(abort);
        assert_eq!(started.load(Ordering::Relaxed), 1);
        assert!(!completed.load(Ordering::Acquire));
        // This is the exact future Coordinator::drop passes to the existing executor.
        let mut transferred = pending.take().expect("cancellation retained cleanup");
        ready.store(true, Ordering::Release);
        assert!(matches!(
            transferred.as_mut().poll(&mut cx),
            Poll::Ready(Ok(()))
        ));
        assert!(completed.load(Ordering::Acquire));
        assert_eq!(started.load(Ordering::Relaxed), 1);
    }
}
