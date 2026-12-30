//! Guest ABIs: which imports an instance gets, and how the engine enters it, ends it and
//! interrupts it. The `wasixv2` ABI ([`crate::Wasixv2`]) is the native one; others (such as WASIX
//! v1) are served by clients of [`Syscalls`] that register here.

use std::sync::Arc;

use wasmer::{
    Function, FunctionEnv, Imports, Instance, Memory, Module, RuntimeError, SharedStore, Store,
    StoreMut, Value,
};
use wlk_abi::{Cstr, DlFlags, DlHandle, DlHandlePtr, U32Ptr, Uptr, UptrPtr};
use wlk_syscalls::{
    Binfmt, Control, Errno, Image, LocalFuture, SignalFrame, SysResult, Syscalls, TaskId,
    ThreadStart, UserSlice, UserSliceMut,
};

use crate::{ExecEnv, ExecError, ImportEnv, LoadError, Loader, Preparation, asyncify};

/// One guest ABI.
pub trait Abi<S>: Send + Sync + 'static
where
    S: Syscalls + Control + Send + Sync + 'static,
{
    /// A short name for logs, such as `wasixv2`.
    fn name(&self) -> &'static str;

    /// Whether `module` targets this ABI, decided from its imports.
    fn matches(&self, module: &Module) -> bool;

    /// [`Abi::matches`] for `image`, a WebAssembly binary not yet compiled, from its import
    /// section alone; a malformed binary matches no ABI. `execve` asks before the point of no
    /// return, so an image no ABI serves fails with `ENOEXEC` (see [`Abis`]'s [`Binfmt`]).
    fn matches_image(&self, image: &[u8]) -> bool;

    /// Optionally creates the ABI owner for one selected process image. `None` keeps the
    /// registered ABI. Selection calls this only on the first matching registration; the
    /// resulting Arc is retained by the image and shared with its future peer instances.
    /// This hook alone provides no address-space ownership or loader publication protocol.
    fn for_image(&self, module: &Module) -> Option<Arc<dyn Abi<S>>> {
        let _ = module;
        None
    }

    /// Host-derived source analysis, when the caller supplied the bytes compiled into this
    /// module. Custom ABIs retain their existing selection behavior.
    fn for_analyzed_image(
        &self,
        module: &Module,
        analysis: crate::table_analysis::TableAnalysis,
    ) -> Option<Arc<dyn Abi<S>>> {
        let _ = analysis;
        self.for_image(module)
    }

    /// Admission for one store attachment. Dynamic image owners override with the mm's
    /// nonce claim; the default remains ownerless and cannot bind into an owned image.
    fn claim_image(
        &self,
        gate: &Arc<wlk_syscalls::LoaderGate>,
    ) -> Result<wlk_syscalls::LoaderAdmission, Errno> {
        gate.admit()
    }

    /// Registers this image's loader cleanup with its current runner. Default/custom
    /// ABIs have no loader jobs and retain their existing executor lifetime.
    fn attach_cleanup(&self, scope: &Arc<wlk_host::LoaderCleanup>) {
        let _ = scope;
    }

    /// Every function import the ABI provides for an instance of `module`. The execution layer
    /// adds the memory import.
    fn imports(
        &self,
        store: &mut StoreMut<'_>,
        env: &FunctionEnv<ExecEnv<S>>,
        module: &Module,
    ) -> Imports;

    /// Optionally supplies store-local imports/state before instantiating the main module.
    /// Default/custom ABIs retain the ordinary imports and bind path. No guest code may
    /// run during preparation; returned state owns no borrow of the context or shared store.
    #[allow(clippy::type_complexity)] // explicit optional store-affine attachment ownership
    fn prepare<'a>(
        &'a self,
        preparation: &'a Preparation<'a, S>,
    ) -> LocalFuture<'a, Result<Option<Box<dyn PreparedImage<S>>>, ExecError>> {
        let _ = preparation;
        Box::pin(async { Ok(None) })
    }

    /// Binds what the execution layer needs of a new instance of a module this ABI matched.
    /// Called once per instance, before any of its code runs, with the task it starts as.
    #[allow(clippy::result_large_err)] // `ExecError` is the crate's error, returned once per instance
    fn bind(
        &self,
        instance: &Instance,
        store: &mut StoreMut<'_>,
        task: TaskId,
        role: Role,
    ) -> Result<Arc<dyn AbiInstance<S>>, ExecError>;

    fn image_layout(
        &self,
        instance: &Instance,
        memory: &wasmer::Memory,
        store: &mut StoreMut<'_>,
        unwind: bool,
    ) -> Option<wlk_syscalls::MemoryLayout> {
        self.low_guard()
            .then(|| crate::memory::image_layout(instance, memory, store, unwind))
            .flatten()
    }
    fn main_stack(&self, instance: &Instance, store: &mut StoreMut<'_>) -> std::ops::Range<u32> {
        crate::memory::main_stack(instance, store)
    }
    fn guardable(&self, instance: &Instance, store: &mut StoreMut<'_>) -> bool {
        self.low_guard() && crate::memory::guardable(instance, store)
    }

    /// Selects the exported process memory when there is no imported memory.
    /// Returning `None` runs the instance without kernel memory or attachment configuration.
    fn exported_memory(&self, instance: &Instance) -> Result<Option<Memory>, wasmer::ExportError> {
        instance.exports.get_memory("memory").cloned().map(Some)
    }

    /// How large an instance's memory may grow, in bytes ([`AbiInstance::memory_limit`]). The
    /// memory a module imports is created with no larger a maximum, so the engine refuses its
    /// `memory.grow` past it. A memory the module defines itself keeps its own maximum.
    fn memory_limit(&self) -> u64 {
        1 << 32
    }

    /// Whether the ABI's modules may get the low guard, the first 64 KiB of linear memory made
    /// inaccessible when the module's layout keeps nothing there (see [`crate::memory`]). Only
    /// an ABI whose libc never touches those addresses says yes; no by default.
    fn low_guard(&self) -> bool {
        false
    }
}

/// Fails a `dl-open` or `dl-sym` with `errno`, writing `message` to its `err` buffer as the WIT
/// says: at most `err.len - 1` bytes and a NUL, nothing when `err.len` is 0. `EFAULT` when the
/// buffer itself is unwritable.
pub async fn dl_error(
    caller: &wlk_syscalls::Caller<'_>,
    err: UserSliceMut,
    message: &str,
    errno: Errno,
) -> SysResult<i32> {
    if err.len > 0 {
        let len = message.len().min(err.len as usize - 1);
        let mut bytes = Vec::with_capacity(len + 1);
        bytes.extend_from_slice(&message.as_bytes()[..len]);
        bytes.push(0);
        err.copy_out(caller.memory(), &bytes)
            .await
            .map_err(|_| Errno::EFAULT)?;
    }
    Ok(-errno.0)
}

/// What a `dl-open`/`dl-sym` of an image without a dynamic loader reports.
const NOT_DYNAMIC: &str = "not a dynamically linked program";

/// Store-affine pre-instantiation state. Consuming bind transfers all prepared
/// instances and leases into the resulting ordinary ABI instance. On failure or
/// cancellation its owner releases them through the existing loader cleanup scope.
pub trait PreparedImage<S: Send + Sync + 'static>: 'static {
    /// Additional imports, merged over the ABI's ordinary imports before instantiation.
    fn imports(&self) -> &Imports;

    #[allow(clippy::result_large_err)]
    fn bind(
        self: Box<Self>,
        instance: &Instance,
        store: &mut StoreMut<'_>,
        task: TaskId,
        role: Role,
    ) -> Result<Arc<dyn AbiInstance<S>>, ExecError>;
}

/// What an instance is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A process image: the first one of a process, or one `execve` loaded.
    Process,
    /// A thread on the shared memory of a process image.
    Thread,
}

/// Lifetime-only custody for compat process registration across image replacement.
/// It must own no Store, instance, memory or guest callback.
pub trait ExecProcessLease: Send + Sync + 'static {}

/// The per-instance half of an [`Abi`]: entry points and the guest-visible interruptions.
pub trait AbiInstance<S: Send + Sync + 'static>: Send + Sync {
    /// The guest entry points the image exports, which the kernel checks before a spawn or a
    /// vfork. ABIs whose entries are not exports of this kind have them all.
    /// Immutable for this binding; execution caches it when installing the binding.
    fn guest_entries(&self) -> wlk_syscalls::GuestEntries {
        wlk_syscalls::GuestEntries::ALL
    }

    /// The guest's `__tls_base`, which a task created without `CLONE_SETTLS` inherits; `None`
    /// for an ABI whose guest manages its TLS base itself.
    fn tls_base(&self) -> Option<&wasmer::Global> {
        None
    }

    /// Whether the runtime can start threads or fork children of this image.
    fn supports_process_creation(&self) -> bool {
        true
    }

    /// Acquires the exact process registration before entry, or moves an already
    /// held vfork child's registration. `process` is its leader, never a thread ID.
    fn retain_exec_process(
        &self,
        process: TaskId,
    ) -> Result<Option<Box<dyn ExecProcessLease>>, RuntimeError> {
        let _ = process;
        Ok(None)
    }

    /// The current store's function table, if the ABI supplies one.
    fn function_table(&self) -> Option<&wasmer::Table> {
        None
    }

    /// Whether this slot's signature is immutable for this image's lifetime.
    /// Static source metadata and managed closure ownership provide this proof.
    fn function_cacheable(&self, function: u32) -> bool {
        let _ = function;
        false
    }

    fn closure_allocate<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        closure: U32Ptr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        let _ = (env, caller, closure);
        Box::pin(async { Err(Errno::EOPNOTSUPP.into()) })
    }

    #[allow(clippy::too_many_arguments)] // the existing closure wire arguments plus import context
    fn closure_prepare<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        backing: u32,
        closure: u32,
        argument_types: UserSlice,
        result_types: UserSlice,
        env_: Uptr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        let _ = (
            env,
            caller,
            backing,
            closure,
            argument_types,
            result_types,
            env_,
        );
        Box::pin(async { Err(Errno::EOPNOTSUPP.into()) })
    }

    fn closure_free<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        closure: u32,
    ) -> LocalFuture<'a, SysResult<i32>> {
        let _ = (env, caller, closure);
        Box::pin(async { Err(Errno::EOPNOTSUPP.into()) })
    }

    #[allow(clippy::too_many_arguments)]
    fn dl_open<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        file: Cstr,
        flags: DlFlags,
        search_path: Cstr,
        caller_addr: Uptr,
        handle: DlHandlePtr,
        err: UserSliceMut,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<i32>> {
        let _ = (env, file, flags, search_path, caller_addr, handle);
        Box::pin(dl_error(caller, err, NOT_DYNAMIC, Errno::EOPNOTSUPP))
    }

    /// Loader work that may call ordinary instrumented guest constructors. The
    /// import owns the exact engine error across its syscall layers.
    #[allow(clippy::too_many_arguments)]
    fn dl_open_with_unwind<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        file: Cstr,
        flags: DlFlags,
        search_path: Cstr,
        caller_addr: Uptr,
        handle: DlHandlePtr,
        err: UserSliceMut,
        unwind: &'a crate::GuestUnwind,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<i32>> {
        let _ = unwind;
        self.dl_open(
            env,
            caller,
            file,
            flags,
            search_path,
            caller_addr,
            handle,
            err,
        )
    }

    /// Read-only resident-handle metadata. This never closes a library or
    /// changes its reference count; ABIs without a loader opt out.
    fn dl_valid_handle<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        handle: DlHandle,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<bool>> {
        let _ = (env, caller, handle);
        Box::pin(async { Err(Errno::EOPNOTSUPP.into()) })
    }

    #[allow(clippy::too_many_arguments)]
    fn dl_sym<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        handle: DlHandle,
        symbol: Cstr,
        caller_addr: Uptr,
        addr: UptrPtr,
        err: UserSliceMut,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<i32>> {
        let _ = (env, handle, symbol, caller_addr, addr);
        Box::pin(dl_error(caller, err, NOT_DYNAMIC, Errno::EOPNOTSUPP))
    }

    fn dl_close<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        handle: DlHandle,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<i32>> {
        let _ = (env, caller, handle);
        Box::pin(async { Err(Errno::EOPNOTSUPP.into()) })
    }

    /// Without a loader nothing is ever queued, so the queue is empty: libc2 drains it before
    /// `main` in every program that links `dlopen`, and aborts on an error.
    fn dl_next_init<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        caller: &'a wlk_syscalls::Caller<'_>,
        ctors: UptrPtr,
    ) -> LocalFuture<'a, wlk_syscalls::SysResult<i32>> {
        let _ = (env, caller, ctors);
        // See #177: review sharing a lazy loader across WASIX v2 executables.
        Box::pin(async { Ok(0) })
    }

    fn prepare_entry<'a>(
        &'a self,
        entry: &'a Entry<'a, S>,
    ) -> LocalFuture<'a, Result<(), RuntimeError>> {
        let _ = entry;
        Box::pin(async { Ok(()) })
    }
    /// Serves this task's part of a loader round in progress. True when a round held the
    /// task, which may have waited in it while other work was queued for it.
    fn loader_work<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
    ) -> LocalFuture<'a, Result<bool, RuntimeError>> {
        let _ = env;
        Box::pin(async { Ok(false) })
    }

    /// Opts into host-only loader work while an exact guest/import future is pending.
    /// The default preserves custom ABI execution and never drives an extra callback.
    fn cooperative_loader(&self) -> bool {
        false
    }

    /// A normal return-to-guest path already owns this store's loader service. The outer
    /// driver must keep polling that path rather than enter the service a second time.
    fn loader_work_busy(&self) -> bool {
        false
    }

    /// Only finite, validated host work may run here: never call wasm, handlers or
    /// constructors. The guest future remains pinned and unpolled until this returns.
    fn loader_work_outside<'a>(
        &'a self,
        entry: &'a Entry<'a, S>,
    ) -> LocalFuture<'a, Result<(), RuntimeError>> {
        let _ = entry;
        Box::pin(async { Ok(()) })
    }

    /// Releases one store's loader resources before its runner retires. Default/custom
    /// ABIs retain their existing lifetime unless they explicitly provide loader cleanup.
    fn retire<'a>(&'a self, entry: &'a Entry<'a, S>) -> LocalFuture<'a, Result<(), RuntimeError>> {
        let _ = entry;
        Box::pin(async { Ok(()) })
    }

    /// Runs the process image from its entry point until the entry returns or the guest unwinds.
    fn start<'a>(&'a self, entry: &'a Entry<'a, S>) -> LocalFuture<'a, Result<(), RuntimeError>>;

    /// What it means when [`AbiInstance::start`] returns normally.
    fn on_entry_return(&self) -> EntryReturn;

    /// Runs the thread entry of the thread whose tid is `tid`, as its creator asked: with
    /// `start.arg`, after setting up the registers `start.registers` holds (with a resolved TLS
    /// base: the execution layer has put in the creator's).
    fn start_thread<'a>(
        &'a self,
        entry: &'a Entry<'a, S>,
        tid: i32,
        start: ThreadStart,
    ) -> LocalFuture<'a, Result<(), RuntimeError>>;

    /// What it means when [`AbiInstance::start_thread`] returns normally.
    fn on_thread_return(&self) -> EntryReturn;

    /// Runs the guest's handling of one signal, calling into the guest with
    /// [`crate::call_guest`]. `restart` says whether the syscall the signal interrupted runs
    /// again once the handler returns; the [`Sigreturn`] says what the handler left. An error,
    /// such as the exception of a `siglongjmp` or an exit, passes through untouched; the
    /// execution layer then reports that the handler did not return.
    fn deliver_signal<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        frame: &'a SignalFrame,
        restart: bool,
    ) -> LocalFuture<'a, Result<Sigreturn, RuntimeError>>;

    /// Resumes a vfork parent after its child `child`, whose pid the parent sees as `pid`,
    /// ended (exited or loaded a new image). The instance already runs as the parent again.
    fn vfork_resume<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        child: TaskId,
        pid: i32,
    ) -> LocalFuture<'a, VforkResume>;

    /// How large the instance's memory may grow, in bytes, by the guest's own `memory.grow`
    /// and by the kernel's mappings: an ABI that uses addresses near the top of the 32-bit
    /// address space for itself keeps the memory below them. All of it by default.
    fn memory_limit(&self) -> u64 {
        1 << 32
    }

    /// The ABI's own state, for its import shims to downcast.
    fn as_any(&self) -> &dyn std::any::Any;
}

/// How an [`AbiInstance`] calls its entry points: each call is the outermost level of guest
/// calls ([`asyncify`]), so that the imports below it may unwind the whole stack, and a fork
/// child can rewind into the same export.
pub struct Entry<'a, S: Send + Sync + 'static> {
    cx: asyncify::Outside<'a, S>,
}

impl<'a, S: Send + Sync + 'static> Entry<'a, S> {
    pub(crate) fn new(env: &'a FunctionEnv<ExecEnv<S>>, store: &'a SharedStore) -> Self {
        Self {
            cx: asyncify::Outside { env, store },
        }
    }

    pub(crate) fn cx(&self) -> &asyncify::Outside<'a, S> {
        &self.cx
    }

    pub fn memory(&self) -> impl wlk_syscalls::UserMemory + '_ {
        crate::memory::OutsideMemory { cx: &self.cx }
    }

    /// An owned handle for finite host cleanup/cancellation work on this store.
    /// Do not retain it in ABI state reachable from this store's own environment.
    pub fn store(&self) -> SharedStore {
        self.cx.store.clone()
    }

    /// Host-only access before guest entry to the environment, with a view of its store that
    /// reads memories, globals and tables; the closure cannot suspend or invoke wasm.
    /// [`Entry::with_env`] changes the store.
    pub async fn with_store<R>(
        &self,
        f: impl FnOnce(&mut ExecEnv<S>, &wasmer::StoreRef<'_>) -> R,
    ) -> Result<R, RuntimeError> {
        use crate::asyncify::Access;
        self.cx.with(f).await
    }

    /// Host-only access to the whole store, for one synchronous slice.
    pub fn with_env<R>(
        &self,
        f: impl FnOnce(wasmer::FunctionEnvMut<'_, ExecEnv<S>>) -> R,
    ) -> Result<R, RuntimeError> {
        use crate::asyncify::Access;
        self.cx.slice(f)
    }

    /// Calls `function`, the export named `export`, with `args`. A fork child of a call made
    /// here calls the export again, with the same arguments, to rewind.
    pub async fn call(
        &self,
        export: &'static str,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        asyncify::call(&self.cx, Some(export), function, args).await
    }

    /// Calls `function` as an entry no fork can come back to, such as a reactor's
    /// `_initialize`: a fork in it fails.
    pub async fn call_once(
        &self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        asyncify::call(&self.cx, None, function, args).await
    }
}

/// What a signal handler left when it returned (`rt_sigreturn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sigreturn {
    /// The mask to restore, or `None` to leave it as delivery set it.
    pub mask: Option<u64>,
    /// Whether the interrupted syscall still runs again: the `restart` delivery was given, unless
    /// the handler cancelled it.
    pub restart: bool,
}

/// The meaning of an entry point returning normally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryReturn {
    /// The task exits with this status: the whole process for a process entry, the thread
    /// for a thread entry (WASI's `_start` and `wasi_thread_start`).
    Exit(i32),
    /// The guest broke the ABI's contract: the process dies of SIGSEGV, as a Linux process
    /// whose entry point returns runs into whatever follows it.
    Fault,
}

/// How a vfork parent resumes.
pub enum VforkResume {
    /// The guest unwound to the vfork point; the current import raises this error, which carries
    /// the guest's exception.
    Unwind(RuntimeError),
    /// The current import returns 0 to the parent.
    ReturnSuccess,
}

/// The registered ABIs, in order: the first one whose [`Abi::matches`] accepts a module serves
/// it. Process images loaded by `execve` and the images of vfork children select through it
/// too, so a program of one ABI may run a program of another; its [`Loader`] compiles them.
pub struct Abis<S> {
    abis: Vec<Arc<dyn Abi<S>>>,
    loader: Arc<dyn Loader>,
    hooks: Vec<Arc<dyn crate::InstantiationHook<S>>>,
    owning_thread: bool,
    source_analysis: Option<(String, crate::table_analysis::TableAnalysis)>,
}

impl<S> Abis<S>
where
    S: Syscalls + Control + Send + Sync + 'static,
{
    /// No ABIs; nothing runs until one is pushed. Images compile with [`crate::Compile`].
    pub fn new() -> Self {
        Self {
            abis: Vec::new(),
            loader: Arc::new(crate::Compile),
            hooks: Vec::new(),
            owning_thread: false,
            source_analysis: None,
        }
    }

    /// Only the native `wasixv2` ABI.
    pub fn wasixv2() -> Self {
        let mut abis = Self::new();
        abis.push(Arc::new(crate::Wasixv2));
        abis
    }

    pub fn push(&mut self, abi: Arc<dyn Abi<S>>) {
        self.abis.push(abi);
    }

    /// Registers a custom binding independently of ABI selection, in registration order.
    pub fn push_instantiation_hook(&mut self, hook: Arc<dyn crate::InstantiationHook<S>>) {
        self.source_analysis = None;
        self.owning_thread |= hook.requires_owning_thread();
        self.hooks.push(hook);
    }

    /// Registers the fallback ABI for commands whose original imports are all declared
    /// by the registered hooks. Call after registering all other ABIs and hooks.
    pub fn push_plain_command(&mut self) {
        self.push(Arc::new(crate::plain::PlainCommand(
            crate::ImportDeclarations::new(&self.hooks),
        )));
    }

    /// Whether any registered binding requires an owning thread, including
    /// bindings which only a dynamically loaded module may eventually request.
    pub fn requires_owning_thread(&self) -> bool {
        self.owning_thread
    }

    /// Reject bindings the engine cannot run before allocating a process.
    pub fn check_thread_profile(&self) -> Result<(), ExecError> {
        if self.requires_owning_thread() && !crate::thread::OwningThread::SUPPORTED {
            return Err(ExecError::OwningThreadUnsupported);
        }
        Ok(())
    }

    pub(crate) fn configure_env(&self, store: &mut StoreMut<'_>, env: &FunctionEnv<ExecEnv<S>>) {
        let data = env.as_mut(store);
        data.loader = self.loader.clone();
        if !self.hooks.is_empty() {
            data.hooks = Some(crate::InstanceHooks::new(self.hooks.clone(), env.clone()));
        }
    }

    /// Checks that `store` can run a guest's imports, which are async host functions.
    ///
    /// The JavaScript backend runs them through JSPI and has no other way, so a worker
    /// without JSPI is refused here, before an import fails to be made.
    pub(crate) fn configure_store(&self, store: &mut Store) -> Result<(), ExecError> {
        #[cfg(feature = "js")]
        if store.is_js() && !store.engine().supports_async() {
            return Err(ExecError::StoreMode(RuntimeError::new(
                "this worker has no JSPI, which the engine needs to run async imports",
            )));
        }
        #[cfg(not(feature = "js"))]
        let _ = store;
        Ok(())
    }

    /// Makes `loader` compile executables and side modules.
    pub fn set_loader(&mut self, loader: Arc<dyn Loader>) {
        self.loader = loader;
    }

    /// What compiles executables and side modules.
    pub fn loader(&self) -> &dyn Loader {
        &*self.loader
    }

    /// Bind one scan of borrowed original source to its compiled module, without retaining or
    /// copying the bytes. The loader must have compiled this exact source. Unknown hooks may
    /// expose/mutate tables, so only hooks with a host table-stability guarantee allow caching.
    pub fn with_image_source(&self, module: &Module, source: &[u8]) -> Self {
        self.with_image_analysis(module, crate::table_analysis::TableAnalysis::scan(source))
    }

    /// Apply this launch's hooks even when an immutable image was scanned earlier.
    pub(crate) fn with_loaded_image(
        &self,
        engine: &wasmer::Engine,
        module: &Module,
        image: &Image,
    ) -> Self {
        match self.loader.table_analysis_cache() {
            Some(cache) => self.with_image_analysis(module, cache.scan(engine.id(), module, image)),
            None => self.with_image_source(module, image.bytes()),
        }
    }

    /// Retains only a proof already computed from this module's exact compiler input.
    pub fn with_image_analysis(
        &self,
        module: &Module,
        analysis: crate::table_analysis::TableAnalysis,
    ) -> Self {
        let analysis = if self
            .hooks
            .iter()
            .all(|hook| hook.preserves_table_signatures())
        {
            analysis
        } else {
            Default::default()
        };
        Self {
            abis: self.abis.clone(),
            loader: self.loader.clone(),
            hooks: self.hooks.clone(),
            owning_thread: self.owning_thread,
            source_analysis: Some((module.info().id.id(), analysis)),
        }
    }

    /// The ABI that serves `module`, if any.
    pub fn select(&self, module: &Module) -> Option<Arc<dyn Abi<S>>> {
        self.abis.iter().find(|abi| abi.matches(module)).map(|abi| {
            let selected = match &self.source_analysis {
                Some((id, analysis)) if *id == module.info().id.id() => {
                    abi.for_analyzed_image(module, *analysis)
                }
                _ => abi.for_image(module),
            };
            selected.unwrap_or_else(|| abi.clone())
        })
    }

    /// Like [`Abis::select`], failing with [`ExecError::NoAbi`].
    #[allow(clippy::result_large_err)]
    pub(crate) fn require(&self, module: &Module) -> Result<Arc<dyn Abi<S>>, ExecError> {
        let abi = self.select(module).ok_or_else(|| {
            match crate::wasixv2::refused_descriptor(module) {
                Some(error) => ExecError::Descriptor(error),
                None => ExecError::NoAbi,
            }
        })?;
        // Before instantiation, so no start function or active segment runs for a module whose
        // declared exports have other types.
        if abi.name() == crate::generated::IMPORT_MODULE {
            crate::exports::check_declared(module)?;
        }
        Ok(abi)
    }
}

/// The formats `execve` starts: images the loader takes ([`Loader::probe`], from the header)
/// that one of the ABIs serves ([`Abi::matches_image`], from the whole image). A loader error
/// other than [`LoadError::Format`] is `EIO`.
impl<S> Binfmt for Abis<S>
where
    S: Syscalls + Control + Send + Sync + 'static,
{
    fn probe(&self, header: &[u8]) -> Result<(), Errno> {
        match self.loader.probe(header) {
            Ok(()) => Ok(()),
            Err(LoadError::Format(errno)) => Err(errno),
            Err(LoadError::Other(err)) => {
                tracing::warn!(%err, "the loader could not probe an image");
                Err(Errno::EIO)
            }
        }
    }

    fn check(&self, image: &Image) -> Result<(), Errno> {
        match self.abis.iter().any(|abi| abi.matches_image(image.bytes())) {
            true => Ok(()),
            false => Err(Errno::ENOEXEC),
        }
    }
}

impl<S> Default for Abis<S>
where
    S: Syscalls + Control + Send + Sync + 'static,
{
    fn default() -> Self {
        Self::wasixv2()
    }
}

#[cfg(all(test, feature = "sys"))]
mod tests {
    use super::*;
    use crate::process::tests::Recorder;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cached_table_analysis_rechecks_hooks_on_each_launch() {
        use crate::table_analysis::TableAnalysisCache;
        use wasmer::Engine;

        struct Cached(TableAnalysisCache);
        impl Loader for Cached {
            fn load<'a>(
                &'a self,
                engine: &'a Engine,
                image: &'a Image,
            ) -> LocalFuture<'a, Result<(Engine, Module), LoadError>> {
                crate::Compile.load(engine, image)
            }
            fn table_analysis_cache(&self) -> Option<&TableAnalysisCache> {
                Some(&self.0)
            }
        }
        struct Unknown;
        impl crate::InstantiationHook<Recorder> for Unknown {
            fn prepare_imports(
                &self,
                _: &Module,
                _: &mut StoreMut<'_>,
                _: &FunctionEnv<ExecEnv<Recorder>>,
                _: &mut Imports,
            ) -> Result<Option<Box<dyn crate::InstanceAttachment>>, RuntimeError> {
                Ok(None)
            }
        }

        let image = Image::shared(Arc::new(
            wat::parse_str(r#"(module (table (export "__indirect_function_table") 1 funcref))"#)
                .unwrap(),
        ));
        let engine = Engine::default();
        let module = Module::new(&engine, image.bytes()).unwrap();
        let mut abis = Abis::<Recorder>::new();
        assert!(abis.loader().table_analysis_cache().is_none());
        abis.set_loader(Arc::new(Cached(TableAnalysisCache::default())));
        let load = |abis: &Abis<Recorder>| abis.with_loaded_image(&engine, &module, &image);
        let warmed = load(&abis);
        assert!(warmed.source_analysis.as_ref().unwrap().1.static_table);
        abis.push_instantiation_hook(Arc::new(Unknown));
        assert!(!load(&abis).source_analysis.unwrap().1.static_table);
        assert!(load(&warmed).source_analysis.unwrap().1.static_table);
    }

    struct Factory {
        accepts: bool,
        specialize: bool,
        calls: Arc<AtomicUsize>,
    }
    impl Abi<Recorder> for Factory {
        fn name(&self) -> &'static str {
            "factory-proof"
        }
        fn matches(&self, _: &Module) -> bool {
            self.accepts
        }
        fn matches_image(&self, _: &[u8]) -> bool {
            self.accepts
        }
        fn for_image(&self, _: &Module) -> Option<Arc<dyn Abi<Recorder>>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.specialize
                .then(|| Arc::new(Unchanged) as Arc<dyn Abi<Recorder>>)
        }
        fn imports(
            &self,
            _: &mut StoreMut<'_>,
            _: &FunctionEnv<ExecEnv<Recorder>>,
            _: &Module,
        ) -> Imports {
            Imports::new()
        }
        fn bind(
            &self,
            _: &Instance,
            _: &mut StoreMut<'_>,
            _: TaskId,
            _: Role,
        ) -> Result<Arc<dyn AbiInstance<Recorder>>, ExecError> {
            unreachable!("selection must not instantiate")
        }
    }
    struct Unchanged;
    impl Abi<Recorder> for Unchanged {
        fn name(&self) -> &'static str {
            "unchanged"
        }
        fn matches(&self, _: &Module) -> bool {
            true
        }
        fn matches_image(&self, _: &[u8]) -> bool {
            true
        }
        fn imports(
            &self,
            _: &mut StoreMut<'_>,
            _: &FunctionEnv<ExecEnv<Recorder>>,
            _: &Module,
        ) -> Imports {
            Imports::new()
        }
        fn bind(
            &self,
            _: &Instance,
            _: &mut StoreMut<'_>,
            _: TaskId,
            _: Role,
        ) -> Result<Arc<dyn AbiInstance<Recorder>>, ExecError> {
            unreachable!("selection must not instantiate")
        }
    }

    #[test]
    fn image_factory_creates_distinct_owners_once_per_selection() {
        let store = Store::default();
        let module = Module::new(&store, wat::parse_str("(module)").unwrap()).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut abis = Abis::new();
        abis.push(Arc::new(Factory {
            accepts: false,
            specialize: true,
            calls: calls.clone(),
        }));
        abis.push(Arc::new(Factory {
            accepts: true,
            specialize: true,
            calls: calls.clone(),
        }));
        abis.push(Arc::new(Factory {
            accepts: true,
            specialize: true,
            calls: calls.clone(),
        }));
        let first = abis.select(&module).unwrap();
        let peer = first.clone();
        let second = abis.require(&module).unwrap();
        assert_eq!(first.name(), "unchanged");
        assert!(Arc::ptr_eq(&first, &peer));
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn image_factory_default_preserves_registration_and_first_match() {
        let store = Store::default();
        let module = Module::new(&store, wat::parse_str("(module)").unwrap()).unwrap();
        let original: Arc<dyn Abi<Recorder>> = Arc::new(Unchanged);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut abis = Abis::new();
        assert!(abis.select(&module).is_none());
        abis.push(original.clone());
        abis.push(Arc::new(Factory {
            accepts: true,
            specialize: true,
            calls: calls.clone(),
        }));
        assert!(Arc::ptr_eq(&original, &abis.select(&module).unwrap()));
        assert!(Arc::ptr_eq(&original, &abis.require(&module).unwrap()));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
