//! The asyncify build configuration: binaryen's `--asyncify` lets the host unwind the guest's
//! wasm call stack into linear memory and rewind it from there. A wasm call stack cannot be
//! copied or returned to otherwise, and fork and `setjmp` without wasm exceptions need both.
//!
//! This module is the ABI-neutral machinery; the imports that use it live with their ABI
//! (wasixv2's in `fork.rs`, other ABIs' through [`import`]).
//!
//! - **Levels.** Every call the host makes into an asyncify instance goes through [`call`] and
//!   is one level: the entry point, and the signal handlers and vfork returns the host runs from
//!   inside imports on top of it. An unwind only reaches the innermost level's call, since host
//!   frames sit between levels.
//! - **Unwind and rewind.** An import asks for the stack with [`unwind`] and returns; the guest
//!   unwinds to the level's call, which does the work the [`Request`] names and rewinds by
//!   calling the same function again. The rewinding guest calls the import again, which takes
//!   the [`Resume`] with [`resumed`] and returns what it says.
//! - **Saved stacks.** [`Request::Save`] records the level's stack, and [`restore`] gives the
//!   error that discards the current stack up to that level, which then rewinds the saved one.
//!   That is `longjmp`: memory stays as it is, and the frames from the level's entry to the
//!   save point come back with their wasm locals as they were saved.
//! - **Lifetime of a saved stack.** A save is named by a [`StackId`] with a generation unique
//!   to the instance, which the import hands to the guest (inside its `jmp_buf`), so a copy of
//!   those bytes restores the same save wherever the guest keeps it. A save stays restorable
//!   until its frame returned, which the host sees in three ways: its level returned; a later
//!   save of the level was made with the shadow stack pointer above it, so a frame that held
//!   the save point was popped; or a later save to the same slot came from a stack of the same
//!   shape (stack pointer and unwound size), which is the same `setjmp` run again or a sibling
//!   call, as a nested frame always adds to the unwound stack. See [`Saved::dead_after`].
//! - **Fork.** [`Request::Fork`] copies the instance (memory, exported mutable globals and the
//!   unwound stack) into a [`ForkImage`] that a new instance rewinds as the child. Only the
//!   outermost level can fork: the levels below would be host frames the copy cannot hold.
//!   Ranges of memory that show a shared object are not copied: the child's memory shows the
//!   same object there. Ranges `MADV_WIPEONFORK` marked are not copied either: they read zero
//!   in the child.

use std::{
    any::Any,
    cell::Cell,
    collections::{HashMap, VecDeque},
    future::Future,
    marker::PhantomData,
    ops::Range,
    pin::Pin,
    rc::{Rc, Weak},
    sync::Arc,
};

use wasmer::{
    AsStoreMut, AsyncCallStore, AsyncEnv, Function, FunctionEnv, FunctionEnvMut, Global, Instance,
    Memory, Module, Mutability, RuntimeError, SharedStore, StoreMut, StoreRef, Value,
};
use wlk_syscalls::{SharedMapping, TaskId};

use crate::{ExecEnv, memory_image::MemoryImage};

/// Pages of linear memory an instance takes, on its first unwind, for its unwound stacks. An
/// unwind that needs more traps.
const BUFFER_PAGES: u32 = 16;
pub(crate) const BUFFER_SIZE: u32 = BUFFER_PAGES * 64 * 1024;
/// asyncify's data header: the position, where an unwind pushes and a rewind pops, and the end.
const HEADER: u32 = 8;

const START_UNWIND: &str = "asyncify_start_unwind";
const STOP_UNWIND: &str = "asyncify_stop_unwind";
const START_REWIND: &str = "asyncify_start_rewind";
const STOP_REWIND: &str = "asyncify_stop_rewind";

/// The shadow stack pointer, which a saved stack restores and a fork child takes over.
const STACK_POINTER: &str = "__stack_pointer";

/// Whether `module` was instrumented with binaryen's asyncify in a way this machinery can use:
/// it exports asyncify's functions and its shadow stack pointer, as libc-built modules do. A
/// module that keeps the stack pointer to itself runs as an uninstrumented one, since neither
/// a saved stack nor a fork child could get its stack pointer back.
pub(crate) fn instrumented(module: &Module) -> bool {
    let required = [
        START_UNWIND,
        STOP_UNWIND,
        START_REWIND,
        STOP_REWIND,
        STACK_POINTER,
    ];
    // Native exports() builds a typed descriptor for each key in this same map.
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    if module.sys_artifact().is_some() {
        let exports = &module.info().exports;
        return required.into_iter().all(|name| exports.contains_key(name));
    }
    required
        .into_iter()
        .all(|name| module.exports().any(|export| export.name() == name))
}

/// A finite external entry's identity. This carries no Store or root authority.
#[doc(hidden)]
#[derive(Clone)]
pub struct HostEntryToken(Arc<()>);

impl HostEntryToken {
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[doc(hidden)]
pub type HostEntryFuture = Pin<Box<dyn Future<Output = Result<Box<[Value]>, RuntimeError>>>>;

/// The embedder's local factory. Only the function pointer and Send identity live
/// in ExecEnv; the local owner stays with the entry that names it.
#[doc(hidden)]
pub type HostEntryInvoke = fn(
    Function,
    SharedStore,
    Vec<Value>,
    Option<Weak<dyn Any>>,
    HostEntryToken,
    usize,
) -> HostEntryFuture;

/// Pure local-owner/finite-row validation. It runs outside every Store borrow;
/// the actual image/token is then rechecked atomically in that checked Store.
#[doc(hidden)]
pub type HostEntryAuthorize =
    fn(Option<Weak<dyn Any>>, &HostEntryToken, usize) -> Result<(), RuntimeError>;

#[derive(Clone)]
pub(crate) struct EntryHook {
    invoke: HostEntryInvoke,
    authorize: HostEntryAuthorize,
    token: HostEntryToken,
    row: usize,
}

struct EntrySnapshot<S: Send + Sync + 'static> {
    hook: EntryHook,
    binding: std::sync::Weak<dyn crate::AbiInstance<S>>,
}

/// Trusted pure import-factory metadata capture. The exact ABI resource remains
/// strongly owned only by the external finite entry row.
#[doc(hidden)]
pub fn capture_host_entry<S: Send + Sync + 'static>(
    env: &ExecEnv<S>,
) -> Option<Arc<dyn Any + Send + Sync>> {
    Some(Arc::new(EntrySnapshot::<S> {
        hook: env.asyncify.as_ref()?.entry_hook.clone()?,
        binding: Arc::downgrade(env.abi.as_ref()?),
    }))
}

/// What an unwind is for, as the import that started it asked.
pub(crate) enum Request {
    /// Record the stack, saved from `slot`, a guest address the import picks (such as its
    /// `jmp_buf`).
    Save { slot: u32 },
    /// Copy the instance for the child task `child`, whose memory shows the objects of `shared`
    /// where the parent's does and reads zero in `wiped`. `tag` comes back to the import on both
    /// sides of the fork.
    Fork {
        child: TaskId,
        tag: Tag,
        shared: Vec<SharedMapping>,
        wiped: Vec<Range<u64>>,
    },
}

/// Data an import passes through a fork to its resumption on both sides.
pub type Tag = Arc<dyn Any + Send + Sync>;

/// What a rewound import returns, after the work its [`Request`] asked for.
pub(crate) enum Resume {
    /// The stack was saved under this id.
    Saved(StackId),
    /// [`restore`] rewound the stack saved here, with this value.
    Restored(i32),
    /// The instance was copied: `child` is the child task in the parent, and `None` in the
    /// child.
    Forked { child: Option<TaskId>, tag: Tag },
}

/// Names one saved stack: the slot it was saved from, its generation, unique in the instance,
/// and its level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackId {
    pub slot: u32,
    pub generation: u64,
    pub level: u32,
}

/// One saved stack: the unwound data and the shadow stack pointer of the save point.
#[derive(Debug)]
pub(crate) struct Saved {
    id: StackId,
    data: Vec<u8>,
    stack_pointer: Value,
}

impl Saved {
    /// Whether a later save of the same level, from `slot` with the shadow stack at
    /// `stack_pointer` and `len` bytes unwound, shows that this save's frame returned.
    ///
    /// Both stack pointers are taken in the saving import, under the same guest function
    /// (libc's `setjmp`), so they compare as the frames that called it. The shadow stack grows
    /// down: a save above this one was made after the frame that held this save point was
    /// popped. At the same stack pointer and slot, a nested frame would have added to the
    /// unwound stack, so a stack of the same size is the same `setjmp` run again or a sibling
    /// call of it.
    fn dead_after(&self, slot: u32, stack_pointer: u64, len: usize) -> bool {
        let own = address(&self.stack_pointer);
        own < stack_pointer
            || (own == stack_pointer && self.id.slot == slot && self.data.len() == len)
    }
}

/// The address a stack pointer global holds.
fn address(value: &Value) -> u64 {
    match *value {
        Value::I32(addr) => u64::from(addr as u32),
        Value::I64(addr) => addr as u64,
        _ => 0,
    }
}

/// Raised to discard the stack up to the level that saved `saved`, which rewinds it.
#[derive(Debug, thiserror::Error)]
#[error("restoring a saved guest stack")]
struct Restore {
    saved: Arc<Saved>,
    val: i32,
}

/// Logical continuation ownership belongs to the active explicit context. The
/// generation allocator and the engine exports/buffer remain instance-wide.
#[derive(Default)]
pub(crate) struct ContextState {
    depth: u32,
    unwinding: Option<Request>,
    resume: Option<Resume>,
    saved: HashMap<u64, Arc<Saved>>,
}

#[cfg(all(test, feature = "native-invocation"))]
impl ContextState {
    pub(crate) fn with_test_depth(depth: u32) -> Self {
        Self {
            depth,
            ..Self::default()
        }
    }
}

/// One asyncify instance's exports and unwind state.
pub(crate) struct Asyncify {
    /// The instance's `asyncify_*` exports.
    exports: wasmer_asyncify::Asyncify,
    stack_pointer: Global,
    /// Exported mutable globals of a numeric type, which a fork copies.
    globals: Vec<(String, Global)>,
    /// The guest address of the unwind buffer (header and data), once taken.
    buffer: Option<u32>,
    /// How many levels are running.
    depth: u32,
    unwinding: Option<Request>,
    resume: Option<Resume>,
    /// Saved stacks by generation; see [`Saved::dead_after`] for when they go.
    saved: HashMap<u64, Arc<Saved>>,
    generation: u64,
    entry_hook: Option<EntryHook>,
}

impl Asyncify {
    #[cfg(all(test, feature = "native-invocation"))]
    pub(crate) fn test_depth(&self) -> u32 {
        self.depth
    }

    pub(crate) fn take_context(&mut self) -> ContextState {
        ContextState {
            depth: std::mem::take(&mut self.depth),
            unwinding: self.unwinding.take(),
            resume: self.resume.take(),
            saved: std::mem::take(&mut self.saved),
        }
    }

    pub(crate) fn put_context(&mut self, state: ContextState) {
        self.depth = state.depth;
        self.unwinding = state.unwinding;
        self.resume = state.resume;
        self.saved = state.saved;
    }

    pub(crate) fn buffer_address(&self) -> Option<u32> {
        self.buffer
    }

    pub(crate) fn reserve_buffer(&mut self, addr: u32) {
        self.buffer = Some(addr);
    }
    /// The asyncify state of `instance`, whose unwind buffer lives in `memory`, or `None` if
    /// its module is not [`instrumented`].
    pub(crate) fn new(
        instance: &Instance,
        store: &mut impl AsStoreMut,
        memory: Memory,
    ) -> Result<Option<Self>, wasmer::ExportError> {
        if !instrumented(instance.module()) {
            return Ok(None);
        }
        let asyncify = wasmer_asyncify::Asyncify::new(&*store, instance, memory)?;
        // The unwind buffer and its header are laid out for 32-bit pointers.
        if asyncify.header_size() != u64::from(HEADER) {
            return Err(wasmer::ExportError::IncompatibleType);
        }
        let exports = &instance.exports;
        let globals = exports
            .iter()
            .filter_map(|(name, export)| match export {
                wasmer::Extern::Global(global) => Some((name.clone(), global.clone())),
                _ => None,
            })
            .filter(|(_, global)| {
                let ty = global.ty(store);
                ty.mutability == Mutability::Var && ty.ty.is_num()
            })
            .collect();
        Ok(Some(Self {
            exports: asyncify,
            stack_pointer: exports.get_global(STACK_POINTER)?.clone(),
            globals,
            buffer: None,
            depth: 0,
            unwinding: None,
            resume: None,
            saved: HashMap::new(),
            generation: 0,
            entry_hook: None,
        }))
    }

    /// Takes over a parent's state in a forked child, which rewinds as `resume` says.
    fn inherit(&mut self, from: &ForkState) {
        self.buffer = Some(from.buffer);
        self.saved = from.saved.clone();
        self.generation = from.generation;
        self.resume = Some(Resume::Forked {
            child: None,
            tag: from.tag.clone(),
        });
    }
}

/// How the execution layer reaches an instance: from outside any guest call (its function
/// environment and store), or from an import (its async environment).
///
/// The store is only ever held for one synchronous slice ([`Access::slice`]), so nothing here
/// waits for it: a slice runs at once, and a guest call takes the store slice by slice.
pub(crate) trait Access<S: Send + Sync + 'static> {
    /// What async calls on this instance's store are made on.
    type Store: AsyncCallStore;

    async fn invoke_function(
        &self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.on_store(async |store| function.call_async(store, args).await)
            .await
    }

    fn local_owner(&self) -> Option<Weak<dyn Any>> {
        None
    }
    fn entry_snapshot(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }

    /// Validate the ORIGINAL factory snapshot inside this actual existing Store
    /// borrow, before the callback can mutate a replacement image's state.
    async fn with_entry<R>(
        &self,
        f: impl FnOnce(&mut ExecEnv<S>, &StoreRef<'_>, Option<EntryHook>) -> R,
    ) -> Result<R, RuntimeError> {
        let snapshot = self.authorized()?;
        self.slice(|mut env| {
            let (data, store) = env.data_and_store();
            let hook = active_hook(snapshot.as_deref(), data)?;
            Ok(f(data, &store, hook))
        })?
    }

    /// [`Access::with_entry`] for work that changes the store itself (growing a memory,
    /// setting a global), which reaches the environment through `data` and `data_mut`.
    fn slice_entry<R>(
        &self,
        f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>, Option<EntryHook>) -> R,
    ) -> Result<R, RuntimeError> {
        let snapshot = self.authorized()?;
        self.slice(|env| {
            let hook = active_hook(snapshot.as_deref(), env.data())?;
            Ok(f(env, hook))
        })?
    }

    /// The entry snapshot this access runs under, once its owner is authorized. This runs
    /// outside every store slice: a Sync host environment must reject a missing/incorrect
    /// owner before the store is taken.
    fn authorized(&self) -> Result<Option<Arc<dyn Any + Send + Sync>>, RuntimeError> {
        let snapshot = self.entry_snapshot();
        if let Some(snapshot) = snapshot.as_deref() {
            let snapshot = snapshot
                .downcast_ref::<EntrySnapshot<S>>()
                .ok_or_else(|| RuntimeError::new("native import has an invalid entry snapshot"))?;
            (snapshot.hook.authorize)(self.local_owner(), &snapshot.hook.token, snapshot.hook.row)?;
        }
        Ok(snapshot)
    }

    /// The store's shared handle, which an embedder's entry factory runs its call on.
    fn shared(&self) -> Result<SharedStore, RuntimeError>;

    /// The instance's environment and store for one synchronous slice. It is an error while
    /// the store is busy, which a slice taken from outside a guest call can find.
    fn slice<R>(
        &self,
        f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>) -> R,
    ) -> Result<R, RuntimeError>;

    /// Runs an async call of `f` on the instance's store. From an import it is an error while
    /// another call of that import is in flight.
    fn on_store<R>(
        &self,
        f: impl AsyncFnOnce(&mut Self::Store) -> Result<R, RuntimeError>,
    ) -> impl Future<Output = Result<R, RuntimeError>>;

    async fn with<R>(
        &self,
        f: impl FnOnce(&mut ExecEnv<S>, &StoreRef<'_>) -> R,
    ) -> Result<R, RuntimeError> {
        self.slice(|mut env| {
            let (data, store) = env.data_and_store();
            f(data, &store)
        })
    }
}

/// The hook of the entry `snapshot` was taken under, checked against the instance as it is
/// now: an image `execve` replaced, or an entry that ended, has none to give.
fn active_hook<S: Send + Sync + 'static>(
    snapshot: Option<&(dyn Any + Send + Sync)>,
    env: &ExecEnv<S>,
) -> Result<Option<EntryHook>, RuntimeError> {
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    let snapshot = snapshot
        .downcast_ref::<EntrySnapshot<S>>()
        .ok_or_else(|| RuntimeError::new("native import has an invalid entry snapshot"))?;
    if !env
        .abi
        .as_ref()
        .is_some_and(|binding| std::sync::Weak::ptr_eq(&snapshot.binding, &Arc::downgrade(binding)))
    {
        return Err(RuntimeError::new(
            "native import belongs to a replaced entry binding",
        ));
    }
    if !env
        .asyncify
        .as_ref()
        .and_then(|a| a.entry_hook.as_ref())
        .is_some_and(|active| {
            active.row == snapshot.hook.row && active.token.same(&snapshot.hook.token)
        })
    {
        return Err(RuntimeError::new(
            "native import belongs to an inactive entry scope",
        ));
    }
    Ok(Some(snapshot.hook.clone()))
}

/// An instance seen from outside any guest call.
pub(crate) struct Outside<'a, S: Send + Sync + 'static> {
    pub(crate) env: &'a FunctionEnv<ExecEnv<S>>,
    pub(crate) store: &'a SharedStore,
}

impl<S: Send + Sync + 'static> Access<S> for Outside<'_, S> {
    type Store = SharedStore;

    fn shared(&self) -> Result<SharedStore, RuntimeError> {
        Ok(self.store.clone())
    }

    fn slice<R>(
        &self,
        f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>) -> R,
    ) -> Result<R, RuntimeError> {
        slice(self.store, |store| f(self.env.clone().into_mut(store)))
    }

    async fn on_store<R>(
        &self,
        f: impl AsyncFnOnce(&mut SharedStore) -> Result<R, RuntimeError>,
    ) -> Result<R, RuntimeError> {
        f(&mut self.store.clone()).await
    }
}

/// One synchronous slice of `store`, taken from outside any guest call.
///
/// It is an error while the store is busy: the holder is below this frame, in another slice
/// or in a call of the store's backend, so the store cannot come free here.
pub(crate) fn slice<R>(
    store: &SharedStore,
    f: impl FnOnce(&mut StoreMut<'_>) -> R,
) -> Result<R, RuntimeError> {
    store
        .try_with(|mut store| f(&mut store))
        .map_err(|busy| RuntimeError::new(busy.to_string()))
}

/// Reports a cleanup step that had no caller to give its error to. Such a step used to wait
/// for the store; a busy store now leaves it undone.
pub(crate) fn report_skipped(step: &'static str, result: Result<(), RuntimeError>) {
    if let Err(error) = result {
        tracing::error!(%error, step, "a cleanup step did not run");
    }
}

/// An import's hold on its instance. The engine lends an async import its store one
/// synchronous slice at a time ([`AsyncEnv::with`]); this lets the helpers an import hands
/// the kernel together (its memory, function operations and dynamic linker) share that one
/// [`AsyncEnv`].
///
/// Each slice and each guest call goes through a handle of its own on that `AsyncEnv`, and
/// the engine decides at each slice whether the store can be had. So a helper reaches the
/// instance while a guest call of the same import waits, as a kernel future that reads guest
/// memory next to one does.
pub struct ImportEnv<'a, S: 'static> {
    /// A handle on the import's `AsyncEnv`, which holds no borrow of the store.
    cx: AsyncEnv<ExecEnv<S>>,
    /// Whether a guest call of this import is in flight ([`Calling`]).
    calling: Cell<bool>,
    snapshot: Option<Arc<dyn Any + Send + Sync>>,
    /// The import's own `AsyncEnv` stays borrowed, so the import reaches its instance
    /// through this alone.
    _cx: PhantomData<&'a mut AsyncEnv<ExecEnv<S>>>,
}

/// The one guest call an [`ImportEnv`] has in flight. Two that overlap would be two guest
/// stacks of one import, which the levels of [`call`] cannot tell apart.
struct Calling<'l>(&'l Cell<bool>);

impl<'l> Calling<'l> {
    fn begin(calling: &'l Cell<bool>) -> Result<Self, RuntimeError> {
        if calling.replace(true) {
            return Err(RuntimeError::new(
                "an import makes one guest call at a time",
            ));
        }
        Ok(Self(calling))
    }
}

impl Drop for Calling<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl<'a, S: Send + Sync + 'static> ImportEnv<'a, S> {
    pub fn new(cx: &'a mut AsyncEnv<ExecEnv<S>>) -> Self {
        Self {
            cx: cx.clone(),
            calling: Cell::new(false),
            snapshot: None,
            _cx: PhantomData,
        }
    }

    /// [`ImportEnv::new`] for an import that an embedder's initialized entry may run: the
    /// entry the import was called under ([`capture_host_entry`]) is checked each time the
    /// import reaches its instance.
    pub fn in_host_entry(cx: &'a mut AsyncEnv<ExecEnv<S>>) -> Self {
        let snapshot = cx.with(|env| capture_host_entry(env.data()));
        Self {
            snapshot,
            ..Self::new(cx)
        }
    }

    /// Borrows the instance's environment and store for one synchronous slice.
    ///
    /// # Panics
    /// Panics inside another slice of the store: the engine lends it to one at a time.
    pub fn with<R>(&self, f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>) -> R) -> R {
        self.cx.clone().with(f)
    }

    /// Calls `function` in the instance and waits for it. The guest may suspend. It is an
    /// error while another guest call of this import is in flight.
    pub async fn call(
        &self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.invoke_function(function, args).await
    }
}

impl<S: Send + Sync + 'static> Access<S> for ImportEnv<'_, S> {
    type Store = AsyncEnv<ExecEnv<S>>;

    async fn invoke_function(
        &self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        // A blocking import cannot drive the JSPI promise of a nested
        // call_dynamic or signal trampoline on the same worker.
        if wlk_host::WaitMode::current() == wlk_host::WaitMode::Worker {
            let _calling = Calling::begin(&self.calling)?;
            return self.with(|mut env| function.call(&mut env, args));
        }
        self.on_store(async |store| function.call_async(store, args).await)
            .await
    }

    fn entry_snapshot(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        self.snapshot.clone()
    }

    fn shared(&self) -> Result<SharedStore, RuntimeError> {
        self.with(|env| env.shared())
            .ok_or_else(|| RuntimeError::new("an initialized entry requires a shared store"))
    }

    // An import's own slice: the engine lends it the store of the call that polls it.
    fn slice<R>(
        &self,
        f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>) -> R,
    ) -> Result<R, RuntimeError> {
        Ok(self.with(f))
    }

    // The nested call has a handle of its own until it ends, so slices of this import still
    // reach the instance while its guest waits.
    async fn on_store<R>(
        &self,
        f: impl AsyncFnOnce(&mut AsyncEnv<ExecEnv<S>>) -> Result<R, RuntimeError>,
    ) -> Result<R, RuntimeError> {
        let _calling = Calling::begin(&self.calling)?;
        f(&mut self.cx.clone()).await
    }
}

/// Every guest call goes through here. A killed task enters its guest no more, and the
/// call counts as guest code a kill interrupts until it ends ([`crate::kill`]).
async fn invoke<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    function: &Function,
    args: Vec<Value>,
    hook: Option<EntryHook>,
) -> Result<Box<[Value]>, RuntimeError> {
    let entry = cx.slice(|env| env.data().enter_guest())??;
    let result = if let Some(hook) = hook {
        (hook.invoke)(
            function.clone(),
            cx.shared()?,
            args,
            cx.local_owner(),
            hook.token,
            hook.row,
        )
        .await
    } else {
        cx.invoke_function(function, &args).await
    };
    // A kick during a nested call leaves the store interrupted while the import that made it
    // runs on: the import leaves the store too.
    if entry.end() && result.is_ok() {
        return Err(crate::kill::interrupted());
    }
    result
}

/// One of asyncify's own exports, with the unwind buffer's address for the two that start an
/// unwind or a rewind.
enum Control {
    StartUnwind(u32),
    StopUnwind,
    StartRewind(u32),
    StopRewind,
}

/// Calls one of asyncify's own exports: as a typed call, or through the entry's own call path,
/// which takes untyped ones.
async fn control<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    exports: &wasmer_asyncify::Asyncify,
    control: Control,
    hook: Option<EntryHook>,
) -> Result<(), RuntimeError> {
    use wasmer_asyncify::HeaderFunction::Ptr32;
    if hook.is_some() {
        let address = |buffer: u32| vec![Value::I32(buffer as i32)];
        let (function, args) = match control {
            Control::StartUnwind(buffer) => (exports.start_unwind_function(), address(buffer)),
            Control::StopUnwind => (exports.stop_unwind_function(), vec![]),
            Control::StartRewind(buffer) => (exports.start_rewind_function(), address(buffer)),
            Control::StopRewind => (exports.stop_rewind_function(), vec![]),
        };
        return invoke(cx, &function, args, hook).await.map(drop);
    }
    // `Asyncify::new` only takes a module whose asyncify exports take 32-bit pointers.
    let wide = || RuntimeError::new("asyncify exports with 64-bit pointers");
    match control {
        Control::StartUnwind(buffer) => {
            let Ptr32(start_unwind) = exports.start_unwind_typed() else {
                return Err(wide());
            };
            cx.on_store(async |store| start_unwind.call_async(store, buffer as i32).await)
                .await
        }
        Control::StopUnwind => {
            cx.on_store(async |store| exports.stop_unwind_typed().call_async(store).await)
                .await
        }
        Control::StartRewind(buffer) => {
            let Ptr32(start_rewind) = exports.start_rewind_typed() else {
                return Err(wide());
            };
            cx.on_store(async |store| start_rewind.call_async(store, buffer as i32).await)
                .await
        }
        Control::StopRewind => {
            cx.on_store(async |store| exports.stop_rewind_typed().call_async(store).await)
                .await
        }
    }
}

/// Finite bookkeeping for explicitly initialized external entry points. The
/// caller installs this value in its outer cancellation custody before enter.
#[doc(hidden)]
pub struct HostEntryCleanup<S: Send + Sync + 'static> {
    environments: Vec<crate::HostEnvironment<S>>,
    store: SharedStore,
    token: HostEntryToken,
    rows: std::cell::RefCell<Vec<Rc<EntryRow<S>>>>,
    retired: std::cell::RefCell<VecDeque<EntryRetired<S>>>,
    finished: std::cell::Cell<bool>,
}

// One callback-bearing resource per disposal action. Exact values stay in the
// external finite cleanup across cancellation and notification/resource panics.
enum EntryRetired<S: Send + Sync + 'static> {
    Tag(Tag),
    Pages(Arc<dyn wlk_pages::SharedPages>),
    Saved(Arc<Saved>),
    Binding(Arc<dyn crate::AbiInstance<S>>),
}

impl<S: Send + Sync + 'static> EntryRetired<S> {
    fn dispose(self) {
        match self {
            Self::Tag(value) => drop(value),
            Self::Pages(value) => drop(value),
            Self::Saved(value) => drop(value),
            Self::Binding(value) => drop(value),
        }
    }
}

struct EntryRow<S: Send + Sync + 'static> {
    environment: FunctionEnv<ExecEnv<S>>,
    binding: Arc<dyn crate::AbiInstance<S>>,
    context: std::sync::Weak<crate::contexts::Shared>,
    baseline: u32,
    level: Option<u32>,
    previous: Option<EntryHook>,
    snapshot: Arc<EntrySnapshot<S>>,
}

struct EntryAccess<'a, S: Send + Sync + 'static> {
    outside: Outside<'a, S>,
    owner: Weak<dyn Any>,
    snapshot: Arc<EntrySnapshot<S>>,
}

impl<S: Send + Sync + 'static> Access<S> for EntryAccess<'_, S> {
    type Store = SharedStore;

    fn entry_snapshot(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(self.snapshot.clone())
    }
    fn local_owner(&self) -> Option<Weak<dyn Any>> {
        Some(self.owner.clone())
    }
    fn shared(&self) -> Result<SharedStore, RuntimeError> {
        self.outside.shared()
    }
    fn slice<R>(
        &self,
        f: impl FnOnce(FunctionEnvMut<'_, ExecEnv<S>>) -> R,
    ) -> Result<R, RuntimeError> {
        self.outside.slice(f)
    }
    async fn on_store<R>(
        &self,
        f: impl AsyncFnOnce(&mut SharedStore) -> Result<R, RuntimeError>,
    ) -> Result<R, RuntimeError> {
        self.outside.on_store(f).await
    }
}

impl<S: wlk_syscalls::Syscalls + wlk_syscalls::Control + Send + Sync + 'static>
    HostEntryCleanup<S>
{
    pub fn new(environments: Vec<crate::HostEnvironment<S>>, store: SharedStore) -> Self {
        Self {
            environments,
            store,
            token: HostEntryToken(Arc::new(())),
            rows: Default::default(),
            retired: Default::default(),
            finished: Default::default(),
        }
    }

    pub fn token(&self) -> HostEntryToken {
        self.token.clone()
    }

    /// All row custody is committed before its first depth/hook mutation. There
    /// are no guest callbacks between the row publication and those assignments.
    pub async fn enter(
        &self,
        factory: HostEntryInvoke,
        authorize: HostEntryAuthorize,
    ) -> Result<(), RuntimeError> {
        slice(&self.store, |store| {
            self.enter_rows(store, factory, authorize)
        })?
    }

    fn enter_rows(
        &self,
        store: &mut StoreMut<'_>,
        factory: HostEntryInvoke,
        authorize: HostEntryAuthorize,
    ) -> Result<(), RuntimeError> {
        for environment in &self.environments {
            let data = environment.environment().as_ref(&*store);
            let binding = data
                .abi
                .clone()
                .ok_or_else(|| RuntimeError::new("initialized entry lost its ABI binding"))?;
            if data.contexts.upgrade().is_some() || data.layout.is_some() {
                return Err(RuntimeError::new(
                    "external initialized entry requires its original main context",
                ));
            }
            let baseline = data.asyncify.as_ref().map_or(0, |a| a.depth);
            let level = data
                .asyncify
                .as_ref()
                .map(|_| {
                    baseline
                        .checked_add(1)
                        .ok_or_else(|| RuntimeError::new("asyncify entry depth exhausted"))
                })
                .transpose()?;
            if data
                .asyncify
                .as_ref()
                .is_some_and(|a| a.entry_hook.is_some())
            {
                return Err(RuntimeError::new(
                    "initialized entry already has an active owner",
                ));
            }
            let index = self.rows.borrow().len();
            let hook = EntryHook {
                invoke: factory,
                authorize,
                token: self.token.clone(),
                row: index,
            };
            let snapshot = Arc::new(EntrySnapshot {
                hook: hook.clone(),
                binding: Arc::downgrade(&binding),
            });
            let row = EntryRow {
                environment: environment.environment().clone(),
                binding,
                context: data.contexts.clone(),
                baseline,
                level,
                previous: data.asyncify.as_ref().and_then(|a| a.entry_hook.clone()),
                snapshot,
            };
            self.rows.borrow_mut().push(Rc::new(row));
            let data = environment.environment().as_mut(store);
            if let Some(a) = &mut data.asyncify {
                a.depth = level.expect("instrumented row has a level");
                a.entry_hook = Some(hook);
            }
        }
        Ok(())
    }

    /// Pure finite-row identity, not Store access, liveness or admission authority.
    pub fn contains(&self, token: &HostEntryToken, row: usize) -> bool {
        !self.finished.get()
            && self.token.same(token)
            && self
                .rows
                .borrow()
                .get(row)
                .is_some_and(|row| row.snapshot.hook.token.same(token))
    }

    /// Checks the captured factory owner against this exact live image and row,
    /// before an embedder is allowed to construct a helper root.
    pub async fn accepts(&self, token: &HostEntryToken, row: usize, actual: &SharedStore) -> bool {
        let same_store = cfg!(feature = "sys") && self.store.ptr_eq(actual);
        if !same_store || self.finished.get() || !self.token.same(token) {
            return false;
        }
        let selected = self.rows.borrow().get(row).map(|row| {
            (
                row.environment.clone(),
                row.binding.clone(),
                row.context.clone(),
                row.level,
            )
        });
        let Some((environment, binding, context, level)) = selected else {
            return false;
        };
        // Preserve the exact supplied capability: the check runs on `actual`.
        slice(actual, |store| {
            let data = environment.as_ref(&*store);
            data.abi
                .as_ref()
                .is_some_and(|actual| Arc::ptr_eq(actual, &binding))
                && data.contexts.ptr_eq(&context)
                && match (&data.asyncify, level) {
                    (Some(a), Some(_)) => a
                        .entry_hook
                        .as_ref()
                        .is_some_and(|hook| hook.row == row && hook.token.same(token)),
                    (None, None) => true,
                    _ => false,
                }
        })
        // A busy store cannot be checked, so the call is not this entry's.
        .unwrap_or(false)
    }

    pub async fn call(
        &self,
        function: &Function,
        args: &[Value],
        owner: Weak<dyn Any>,
        factory: HostEntryInvoke,
        authorize: HostEntryAuthorize,
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.enter(factory, authorize).await?;
        loop {
            let result = factory(
                function.clone(),
                self.store.clone(),
                args.to_vec(),
                Some(owner.clone()),
                self.token.clone(),
                0,
            )
            .await;
            let mut requester = None;
            // Inspect every row before touching shared asyncify exports. Only the
            // real requesting environment may settle the single guest call.
            let rows = self
                .rows
                .borrow()
                .iter()
                .map(|row| {
                    (
                        row.environment.clone(),
                        row.level,
                        row.snapshot.clone(),
                        row.context.clone(),
                    )
                })
                .collect::<Vec<_>>();
            for (environment, level, snapshot, context) in rows {
                let Some(level) = level else {
                    continue;
                };
                let cx = EntryAccess {
                    outside: Outside {
                        env: &environment,
                        store: &self.store,
                    },
                    owner: owner.clone(),
                    snapshot: snapshot.clone(),
                };
                let requested = cx
                    .with(|env, _| {
                        let binding = env.abi.as_ref().is_some_and(|binding| {
                            std::sync::Weak::ptr_eq(&snapshot.binding, &Arc::downgrade(binding))
                        });
                        binding
                            && env.contexts.ptr_eq(&context)
                            && env.asyncify.as_ref().is_some_and(|a| {
                                if !a.entry_hook.as_ref().is_some_and(|hook| {
                                    hook.row == snapshot.hook.row
                                        && hook.token.same(&snapshot.hook.token)
                                }) {
                                    return false;
                                }
                                if result.is_ok() {
                                    a.unwinding.is_some()
                                } else {
                                    result
                                        .as_ref()
                                        .err()
                                        .and_then(|err| err.downcast_ref::<Restore>())
                                        .is_some_and(|restore| {
                                            restore.saved.id.level == level
                                                && a.saved
                                                    .get(&restore.saved.id.generation)
                                                    .is_some_and(|saved| {
                                                        Arc::ptr_eq(saved, &restore.saved)
                                                    })
                                        })
                                }
                            })
                    })
                    .await?;
                if requested {
                    if requester.is_some() {
                        return Err(RuntimeError::new(
                            "multiple initialized environments requested the same unwind",
                        ));
                    }
                    requester = Some((environment, level, snapshot));
                }
            }
            let Some((environment, level, snapshot)) = requester else {
                return result;
            };
            let cx = EntryAccess {
                outside: Outside {
                    env: &environment,
                    store: &self.store,
                },
                owner: owner.clone(),
                snapshot,
            };
            match settle(&cx, level, Some("_start"), args, result).await? {
                None => continue,
                Some(values) => return Ok(values),
            }
        }
    }

    /// Called only after ALL actual owned guest/helper futures have dropped and
    /// their physical/write-epoch observers settled. Replaced ABI states are not
    /// reset. The finite hook and all abandoned nested levels belong to this token.
    pub async fn finish(&self, mut dispose: impl FnMut(Box<dyn FnOnce()>)) {
        if self.finished.get() {
            return;
        }
        let rows = self.rows.borrow().clone();
        if !rows.is_empty() {
            let reset = slice(&self.store, |store| {
                let mut bindings = Vec::new();
                for row in &rows {
                    let data = row.environment.as_mut(store);
                    let same_image = data
                        .abi
                        .as_ref()
                        .is_some_and(|actual| Arc::ptr_eq(actual, &row.binding))
                        && data.contexts.ptr_eq(&row.context);
                    let mut resources = VecDeque::new();
                    // Retain a last ABI reference in guarded disposal custody BEFORE
                    // any row can drop on unlock unwind or callback reentry.
                    bindings.push(EntryRetired::Binding(row.binding.clone()));
                    if same_image
                        && let Some(a) = &mut data.asyncify
                        && a.entry_hook
                            .as_ref()
                            .is_some_and(|hook| hook.token.same(&self.token))
                    {
                        a.depth = row.baseline;
                        a.entry_hook = row.previous.clone();
                        if let Some(Request::Fork { tag, shared, .. }) = a.unwinding.take() {
                            resources.push_back(EntryRetired::Tag(tag));
                            for mapping in shared {
                                resources.push_back(EntryRetired::Pages(mapping.pages));
                            }
                        }
                        if let Some(Resume::Forked { tag, .. }) = a.resume.take() {
                            resources.push_back(EntryRetired::Tag(tag));
                        }
                        let saved = std::mem::take(&mut a.saved);
                        for (generation, saved) in saved {
                            if saved.id.level <= row.baseline {
                                a.saved.insert(generation, saved);
                            } else {
                                resources.push_back(EntryRetired::Saved(saved));
                            }
                        }
                    }
                    self.retired.borrow_mut().extend(resources);
                }
                self.retired.borrow_mut().extend(bindings);
                // All resets and guarded resource custody commit BEFORE the slice ends.
                self.rows.borrow_mut().clear();
            });
            report_skipped("the reset of a host entry's rows", reset);
        }
        drop(rows); // every callback-bearing binding still has queued custody
        loop {
            let next = self.retired.borrow_mut().pop_front();
            let Some(next) = next else {
                break;
            };
            // The CAPI caller catches/stamps at this ORIGINAL drop, before
            // invoking any later destructor. No callback runs under a borrow.
            dispose(Box::new(move || next.dispose()));
        }
        self.finished.set(true);
    }
}

/// Whether an import running now could have the whole stack unwound: the instance is
/// instrumented and the import runs in the outermost level.
pub(crate) async fn whole_stack<S: Send + Sync + 'static>(cx: &impl Access<S>) -> bool {
    cx.with_entry(|env, _, _| env.asyncify.as_ref().is_some_and(|a| a.depth == 1))
        .await
        .unwrap_or(false)
}

/// Calls `function` as one level of guest calls on the instance behind `cx` and carries out
/// the unwinds and rewinds that its imports ask for, until it returns or fails for good.
/// `entry` names `function` as an export, which a fork child calls to rewind; only an entry
/// point has one.
pub(crate) async fn call<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    entry: Option<&'static str>,
    function: &Function,
    args: &[Value],
) -> Result<Box<[Value]>, RuntimeError> {
    let (level, owner, hook) = cx
        .with_entry(|env, _, hook| {
            let owner = env
                .contexts
                .upgrade()
                .filter(|group| group.task() == env.task)
                .map(|group| (Arc::downgrade(&group), group.current()));
            let level = env.asyncify.as_mut().map(|a| {
                a.depth += 1;
                (a.depth, a.exports.clone())
            });
            (level, owner, hook)
        })
        .await?;
    let Some((level, exports)) = level else {
        return invoke(cx, function, args.to_vec(), hook).await;
    };
    let mut host = Level {
        cx,
        level,
        entry,
        args,
        hook,
        owner: owner.clone(),
        pending: None,
        taken: None,
        state: PhantomData,
    };
    let result = exports.call_with(&mut host, function, args).await;
    drop(host);
    let _pending = crate::contexts::PendingError::new(owner, result.as_ref().err());
    cx.with_entry(|env, _, _| {
        let a = env.asyncify.as_mut().expect("entered above");
        a.depth -= 1;
        if result.is_err() {
            // An unwind or rewind the error cut short (a trap on the way, an unwound stack
            // that did not fit) never finishes; left set, it would keep the preemption points
            // from delivering for the rest of the instance's life.
            a.unwinding = None;
            a.resume = None;
        }
        // Stacks saved in this level cannot be restored once it returned.
        a.saved.retain(|_, saved| saved.id.level < level);
    })
    .await?;
    result
}

/// After one call of a level's function, which the caller made itself: its values, `None` to
/// call it again because a rewind started, or the error that ends the level.
async fn settle<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    level: u32,
    entry: Option<&'static str>,
    args: &[Value],
    result: Result<Box<[Value]>, RuntimeError>,
) -> Result<Option<Box<[Value]>>, RuntimeError> {
    // One access to the store gives the exports and what the call left. A failed call leaves
    // its unwind where it is, for the entry to dispose of.
    let returned = result.is_ok();
    let asyncify = cx
        .with_entry(|env, _, hook| {
            let a = env.asyncify.as_mut()?;
            let unwinding = if returned { a.unwinding.take() } else { None };
            Some((a.exports.clone(), hook, unwinding))
        })
        .await?;
    let Some((exports, hook, unwinding)) = asyncify else {
        return result.map(Some);
    };
    let mut host = Level {
        cx,
        level,
        entry,
        args,
        hook,
        owner: None,
        pending: None,
        taken: Some(unwinding),
        state: PhantomData,
    };
    exports.settle(&mut host, result).await
}

/// One level of guest calls, which [`wasmer_asyncify::Asyncify::call_with`] drives: it calls
/// the level's function, stops each unwind and starts each rewind, and this does the work in
/// between.
struct Level<'a, C, S> {
    cx: &'a C,
    level: u32,
    entry: Option<&'static str>,
    args: &'a [Value],
    hook: Option<EntryHook>,
    owner: Option<(std::sync::Weak<crate::contexts::Shared>, u64)>,
    /// The error of the last call of the function, which stays attached to the level until
    /// the function is called again or the level ends.
    pending: Option<crate::contexts::PendingError>,
    /// What the last call left, when the caller already took it from the store.
    taken: Option<Option<Request>>,
    state: PhantomData<fn() -> S>,
}

impl<C: Access<S>, S: Send + Sync + 'static> wasmer_asyncify::AsyncifyHost for Level<'_, C, S> {
    type Unwind = Request;

    async fn invoke(
        &mut self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.pending = None;
        let result = invoke(self.cx, function, args.to_vec(), self.hook.clone()).await;
        self.pending = Some(crate::contexts::PendingError::new(
            self.owner.clone(),
            result.as_ref().err(),
        ));
        result
    }

    async fn stop_unwind(
        &mut self,
        asyncify: &wasmer_asyncify::Asyncify,
    ) -> Result<(), RuntimeError> {
        control(self.cx, asyncify, Control::StopUnwind, self.hook.clone()).await
    }

    async fn start_rewind(
        &mut self,
        asyncify: &wasmer_asyncify::Asyncify,
        header: u64,
    ) -> Result<(), RuntimeError> {
        let buffer = u32::try_from(header).map_err(|_| fault(wlk_syscalls::Fault))?;
        control(
            self.cx,
            asyncify,
            Control::StartRewind(buffer),
            self.hook.clone(),
        )
        .await
    }

    async fn take_unwind(&mut self) -> Result<Option<Request>, RuntimeError> {
        if let Some(taken) = self.taken.take() {
            return Ok(taken);
        }
        self.cx
            .with_entry(|env, _, _| env.asyncify.as_mut()?.unwinding.take())
            .await
    }

    /// Does the work the unwound level asked for, and has the level rewind to the import
    /// that asked.
    async fn unwound(
        &mut self,
        request: Request,
    ) -> Result<wasmer_asyncify::Unwound, RuntimeError> {
        let cx = self.cx;
        let resume = match request {
            Request::Save { slot } => Resume::Saved(save(cx, self.level, slot).await?),
            Request::Fork {
                child,
                tag,
                shared,
                wiped,
            } => {
                let entry = self.entry.filter(|_| self.level == 1).ok_or_else(|| {
                    RuntimeError::new("fork from a guest call that is not the entry point")
                })?;
                let image = snapshot(cx, entry, self.args, tag.clone(), shared, &wiped).await?;
                let spawner = cx.with_entry(|env, _, _| env.proc.spawner.clone()).await?;
                spawner.fork(child, image);
                Resume::Forked {
                    child: Some(child),
                    tag,
                }
            }
        };
        let buffer = cx
            .with_entry(|env, _, _| {
                let a = env.asyncify.as_mut().expect("unwound above");
                a.resume = Some(resume);
                a.buffer.expect("an unwind has a buffer")
            })
            .await?;
        Ok(wasmer_asyncify::Unwound::Rewind {
            header: buffer.into(),
        })
    }

    /// A [`restore`] of a stack this level saved rewinds that stack; any other error ends
    /// the level.
    async fn failed(&mut self, error: RuntimeError) -> Result<u64, RuntimeError> {
        // Cancellation custody can share this error while bookkeeping awaits
        // the Store. Classifying a restore must not require a unique Arc.
        let Some(restore) = error
            .downcast_ref::<Restore>()
            .filter(|restore| restore.saved.id.level == self.level)
        else {
            return Err(error);
        };
        let (saved, val) = (restore.saved.clone(), restore.val);
        rewind_saved(self.cx, &saved, val).await.map(u64::from)
    }
}

/// Forgets the stack saved as `id`, whose snapshot never reached the guest.
pub(crate) async fn discard<S: Send + Sync + 'static>(
    env: &ImportEnv<'_, S>,
    id: StackId,
) -> Result<(), RuntimeError> {
    Access::with(env, |data, _| {
        if let Some(a) = data.asyncify.as_mut() {
            a.saved.remove(&id.generation);
        }
    })
    .await
}

/// Records the just unwound stack of `level`, saved from `slot`, and drops the saves of the
/// level whose frames this shows returned.
async fn save<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    level: u32,
    slot: u32,
) -> Result<StackId, RuntimeError> {
    cx.slice_entry(|mut env, _| {
        let memory = env.data().memory.clone().expect("an instance has memory");
        let a = env.data().asyncify.as_ref().expect("unwound above");
        let buffer = a.buffer.expect("an unwind has a buffer");
        let global = a.stack_pointer.clone();
        let read = |addr: u32, buf: &mut [u8]| {
            crate::memory::read(&memory, &env, addr, buf).map_err(fault)
        };
        let mut header = [0u8; 4];
        read(buffer, &mut header)?;
        let end = u32::from_le_bytes(header);
        let mut data = vec![0; end.saturating_sub(buffer + HEADER) as usize];
        read(buffer + HEADER, &mut data)?;
        let stack_pointer = global.get(&mut env);
        let sp = address(&stack_pointer);
        let a = env.data_mut().asyncify.as_mut().expect("unwound above");
        a.generation += 1;
        let id = StackId {
            slot,
            generation: a.generation,
            level,
        };
        a.saved
            .retain(|_, old| old.id.level != level || !old.dead_after(slot, sp, data.len()));
        a.saved.insert(
            id.generation,
            Arc::new(Saved {
                id,
                data,
                stack_pointer,
            }),
        );
        Ok(id)
    })?
}

/// Puts `saved` back into the unwind buffer, for the level to rewind it; the import that saved
/// it resumes with `val`. Returns the buffer's address.
async fn rewind_saved<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    saved: &Saved,
    val: i32,
) -> Result<u32, RuntimeError> {
    cx.slice_entry(|mut env, _| {
        let data = env.data();
        let memory = data.memory.clone().expect("an instance has memory");
        let (low_guard, read_only) = (data.low_guard, data.read_only.clone());
        let a = data.asyncify.as_ref().expect("saved stacks are asyncify's");
        let buffer = a.buffer.expect("a saved stack went through the buffer");
        let stack_pointer = a.stack_pointer.clone();
        let end = buffer + HEADER + saved.data.len() as u32;
        let write = |addr: u32, bytes: &[u8]| {
            crate::memory::write(&memory, low_guard, &read_only, &env, addr, bytes).map_err(fault)
        };
        let mut header = [0u8; HEADER as usize];
        header[..4].copy_from_slice(&end.to_le_bytes());
        header[4..].copy_from_slice(&(buffer + BUFFER_SIZE).to_le_bytes());
        write(buffer, &header)?;
        write(buffer + HEADER, &saved.data)?;
        stack_pointer.set(&mut env, saved.stack_pointer.clone())?;
        let a = env.data_mut().asyncify.as_mut();
        a.expect("saved stacks are asyncify's").resume = Some(Resume::Restored(val));
        Ok::<_, RuntimeError>(buffer)
    })?
}

/// Starts unwinding the calling level's stack for `request`. The import returns afterwards
/// (any value), and is called again once the work is done.
pub(crate) async fn unwind<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    request: Request,
) -> Result<(), RuntimeError> {
    let buffer = buffer(cx).await?;
    let start_unwind = cx
        .with_entry(|env, store, hook| {
            let mut header = [0u8; HEADER as usize];
            header[..4].copy_from_slice(&(buffer + HEADER).to_le_bytes());
            header[4..].copy_from_slice(&(buffer + BUFFER_SIZE).to_le_bytes());
            env.write_memory(store, buffer, &header).map_err(fault)?;
            let a = env.asyncify.as_mut().ok_or_else(not_instrumented)?;
            a.unwinding = Some(request);
            Ok::<_, RuntimeError>((a.exports.clone(), hook.clone()))
        })
        .await??;
    control(
        cx,
        &start_unwind.0,
        Control::StartUnwind(buffer),
        start_unwind.1,
    )
    .await
}

/// A thread's unwind buffer uses the existing kernel allocator before guest entry. Unlike
/// a process image's fixed reservation, every thread needs a distinct buffer on shared memory.
pub(crate) async fn prepare_buffer<S>(cx: &Outside<'_, S>) -> Result<(), RuntimeError>
where
    S: wlk_syscalls::Syscalls + wlk_syscalls::Control + Send + Sync + 'static,
{
    let request = cx
        .with_entry(|env, _, _| {
            (env.layout.is_some() && env.asyncify.as_ref().is_some_and(|a| a.buffer.is_none()))
                .then(|| (env.syscalls.clone(), env.task))
        })
        .await?;
    if let Some((syscalls, task)) = request {
        use wlk_abi::{Fd, MapFlags, ProtFlags};
        let memory = crate::memory::OutsideMemory { cx };
        let caller = wlk_syscalls::Caller::new(task, &memory);
        let addr = syscalls
            .mmap(
                &caller,
                0,
                BUFFER_SIZE,
                ProtFlags::PROT_READ | ProtFlags::PROT_WRITE,
                MapFlags::MAP_PRIVATE | MapFlags::MAP_ANONYMOUS,
                Fd(-1),
                0,
            )
            .await
            .map_err(|err| RuntimeError::new(format!("no memory for unwinding: {err:?}")))?;
        cx.with_entry(|env, _, _| {
            env.asyncify
                .as_mut()
                .expect("checked above")
                .reserve_buffer(addr)
        })
        .await?;
    }
    Ok(())
}

/// Back the reserved unwind buffer on first use. Unknown layouts retain lazy growth at the
/// end of memory; known layouts never grow beyond their reservation.
async fn buffer<S: Send + Sync + 'static>(cx: &impl Access<S>) -> Result<u32, RuntimeError> {
    cx.slice_entry(|mut env, _| {
        let memory = env.data().memory.clone().expect("an instance has memory");
        let a = env.data().asyncify.as_ref().ok_or_else(not_instrumented)?;
        if let Some(buffer) = a.buffer {
            let size = memory.view(&env).data_size();
            let end = u64::from(buffer) + u64::from(BUFFER_SIZE);
            if end > size {
                memory
                    .grow(&mut env, (end - size).div_ceil(65536) as u32)
                    .map_err(|err| RuntimeError::new(format!("no memory for unwinding: {err}")))?;
            }
            return Ok(buffer);
        }
        let previous = memory
            .grow(&mut env, BUFFER_PAGES)
            .map_err(|err| RuntimeError::new(format!("no memory for unwinding: {err}")))?;
        let buffer = u32::try_from(previous.bytes().0)
            .map_err(|_| RuntimeError::new("no memory for unwinding"))?;
        let a = env.data_mut().asyncify.as_mut();
        a.expect("checked above").buffer = Some(buffer);
        Ok(buffer)
    })?
}

/// The [`Resume`] of the import the guest is rewinding into, which ends the rewind; `None` when
/// the import is called normally.
pub(crate) async fn resumed<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
) -> Result<Option<Resume>, RuntimeError> {
    let resumed = cx
        .with_entry(|env, _, hook| {
            let a = env.asyncify.as_mut()?;
            Some((a.resume.take()?, (a.exports.clone(), hook.clone())))
        })
        .await?;
    let Some((resume, stop_rewind)) = resumed else {
        return Ok(None);
    };
    control(cx, &stop_rewind.0, Control::StopRewind, stop_rewind.1).await?;
    Ok(Some(resume))
}

/// The error that discards the guest's stack up to the level that saved `id`, which then
/// rewinds that stack, so that its import resumes with [`Resume::Restored`]`(val)`. The import
/// returns it. Fails if `id` is not a saved stack of a level still running.
pub(crate) async fn restore<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    id: StackId,
    val: i32,
) -> RuntimeError {
    let saved = cx
        .with_entry(|env, _, _| {
            let Some(a) = env.asyncify.as_ref() else {
                return Err(not_instrumented());
            };
            match a.saved.get(&id.generation) {
                Some(saved) if saved.id == id && id.level <= a.depth => Ok(saved.clone()),
                _ => Err(RuntimeError::new(format!(
                    "restoring a stack that was not saved, or whose call returned: requested {id:?}, current level {}, retained {:?}",
                    a.depth,
                    a.saved.values().map(|saved| saved.id).collect::<Vec<_>>()
                ))),
            }
        })
        .await;
    match saved {
        Ok(Ok(saved)) => RuntimeError::user(Box::new(Restore { saved, val })),
        Ok(Err(error)) | Err(error) => error,
    }
}

/// A copy of an instance for a forked child.
pub(crate) struct ForkImage {
    pub(crate) module: Module,
    /// Linear memory, unwound stack included, but for `shared`.
    pub(crate) memory: MemoryImage,
    /// The ranges of memory that show shared objects, which the child's memory shows too.
    pub(crate) shared: Vec<SharedMapping>,
    /// Exported mutable globals and their values.
    pub(crate) globals: Vec<(String, Value)>,
    /// The entry point the child calls to rewind, and its arguments.
    pub(crate) entry: &'static str,
    pub(crate) args: Vec<Value>,
    state: ForkState,
}

/// The asyncify state a child takes over.
struct ForkState {
    buffer: u32,
    saved: HashMap<u64, Arc<Saved>>,
    generation: u64,
    tag: Tag,
}

impl ForkImage {
    /// Makes `asyncify`, a fresh instance of the image with this memory and these globals,
    /// rewind as the child: it calls `entry` through [`call`], after [`start_rewind`].
    pub(crate) fn adopt(&self, asyncify: &mut Asyncify) {
        asyncify.inherit(&self.state);
    }

    pub(crate) fn buffer(&self) -> u32 {
        self.state.buffer
    }
}

/// Copies the instance behind `cx`, whose outermost level just unwound, but for the ranges of
/// memory that show the objects of `shared`, and with `wiped` reading zero.
async fn snapshot<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    entry: &'static str,
    args: &[Value],
    tag: Tag,
    shared: Vec<SharedMapping>,
    wiped: &[Range<u64>],
) -> Result<ForkImage, RuntimeError> {
    cx.slice_entry(|mut env, _| {
        let data = env.data();
        let module = data
            .proc
            .module
            .clone()
            .ok_or_else(|| RuntimeError::new("fork needs the instance's module"))?;
        let memory = data.memory.clone().expect("an instance has memory");
        let a = data.asyncify.as_ref().expect("unwound above");
        let ranges: Vec<_> = shared
            .iter()
            .map(|mapping| {
                let start = u64::from(mapping.addr);
                start..start + mapping.len
            })
            .collect();
        let skipped = (&ranges[..], wiped);
        let image = MemoryImage::capture(&memory, &env, skipped, data.base.as_ref())
            .map_err(|_| RuntimeError::new("cannot copy guest memory"))?;
        let exported = a.globals.clone();
        // Stacks saved in the levels above cannot be restored in the child.
        let saved = a
            .saved
            .iter()
            .filter(|(_, saved)| saved.id.level == 1)
            .map(|(&generation, saved)| (generation, saved.clone()))
            .collect();
        let state = ForkState {
            buffer: a.buffer.expect("an unwind has a buffer"),
            saved,
            generation: a.generation,
            tag,
        };
        let globals = exported
            .into_iter()
            .map(|(name, global)| {
                let value = global.get(&mut env);
                (name, value)
            })
            .collect();
        Ok(ForkImage {
            module,
            memory: image,
            shared,
            globals,
            entry,
            args: args.to_vec(),
            state,
        })
    })?
}

/// Starts rewinding a fork child's stack; the child then calls its entry point through
/// [`call`].
pub(crate) async fn start_rewind<S: Send + Sync + 'static>(
    cx: &impl Access<S>,
    buffer: u32,
) -> Result<(), RuntimeError> {
    let start_rewind = cx
        .with_entry(|env, _, hook| {
            env.asyncify
                .as_ref()
                .map(|a| (a.exports.clone(), hook.clone()))
        })
        .await?
        .ok_or_else(not_instrumented)?;
    control(
        cx,
        &start_rewind.0,
        Control::StartRewind(buffer),
        start_rewind.1,
    )
    .await
}

fn fault(_: wlk_syscalls::Fault) -> RuntimeError {
    RuntimeError::new("unwind buffer outside guest memory")
}

fn not_instrumented() -> RuntimeError {
    RuntimeError::new("the module is not instrumented with asyncify")
}

/// The asyncify machinery for the imports of ABIs other than wasixv2, which reach their
/// instance through its async function environment.
pub mod import {
    use wasmer::RuntimeError;
    use wlk_syscalls::TaskId;

    use super::{ImportEnv, Request, Resume, StackId, Tag};

    /// How an import the guest rewinds into ended.
    pub enum Resumed {
        /// [`save`] saved the stack under this id.
        Saved(StackId),
        /// [`restore`] rewound a saved stack with this value.
        Restored(i32),
        /// A fork copied the instance: `child` is the child in the parent, with its pid as the
        /// parent sees it, and `None` in the child; `payload` is what the import gave
        /// [`set_fork_payload`] before it forked.
        Forked {
            child: Option<(TaskId, i32)>,
            payload: Option<Tag>,
        },
    }

    /// Whether the instance is instrumented with asyncify.
    pub async fn instrumented<S: Send + Sync + 'static>(env: &ImportEnv<'_, S>) -> bool {
        super::Access::with_entry(env, |data, _, _| data.asyncify.is_some())
            .await
            .unwrap_or(false)
    }

    /// The outcome of the import the guest is rewinding into, which ends the rewind; `None`
    /// when the import is called normally. Every import that unwinds calls this first.
    pub async fn resumed<S: Send + Sync + 'static>(
        env: &ImportEnv<'_, S>,
    ) -> Result<Option<Resumed>, RuntimeError> {
        Ok(super::resumed(env).await?.map(|resume| match resume {
            Resume::Saved(id) => Resumed::Saved(id),
            Resume::Restored(val) => Resumed::Restored(val),
            Resume::Forked { child, tag } => Resumed::Forked {
                child: child.map(|child| (child, crate::fork::child_pid(&tag).unwrap_or_default())),
                payload: crate::fork::payload(&tag),
            },
        }))
    }

    /// Starts unwinding the stack to save it from `slot`; the import returns afterwards and
    /// resumes with [`Resumed::Saved`].
    pub async fn save<S: Send + Sync + 'static>(
        env: &ImportEnv<'_, S>,
        slot: u32,
    ) -> Result<(), RuntimeError> {
        super::unwind(env, Request::Save { slot }).await
    }

    /// The error that rewinds the stack saved as `id`, whose import resumes with
    /// [`Resumed::Restored`]`(val)`; the import returns it.
    pub async fn restore<S: Send + Sync + 'static>(
        env: &ImportEnv<'_, S>,
        id: StackId,
        val: i32,
    ) -> RuntimeError {
        super::restore(env, id, val).await
    }

    /// Hands `payload` to both sides of the fork the import is about to start (with `clone`),
    /// in [`Resumed::Forked`].
    pub async fn set_fork_payload<S: Send + Sync + 'static>(env: &ImportEnv<'_, S>, payload: Tag) {
        env.with(|mut env| env.data_mut().fork_payload = Some(payload));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASYNCIFY_MODULE: &str = r#"(module
        (memory (export "memory") 1)
        (func (export "asyncify_stop_rewind"))
        (global (export "__stack_pointer") (mut i32) (i32.const 1024))
        (func (export "asyncify_start_unwind") (param i32))
        (func (export "asyncify_stop_unwind"))
        (func (export "asyncify_start_rewind") (param i32)))"#;

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn instrumented_requires_every_exact_export_name() {
        let store = wasmer::Store::default();
        let module = Module::new(&store, wat::parse_str(ASYNCIFY_MODULE).unwrap()).unwrap();
        assert!(instrumented(&module));
        for missing in [
            START_UNWIND,
            STOP_UNWIND,
            START_REWIND,
            STOP_REWIND,
            STACK_POINTER,
        ] {
            let source = ASYNCIFY_MODULE.replace(missing, &format!("{missing}_other"));
            let module = Module::new(&store, wat::parse_str(source).unwrap()).unwrap();
            assert!(!instrumented(&module), "missing {missing}");
        }
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn instrumented_leaves_type_checks_to_instance_binding() {
        let mut store = wasmer::Store::default();
        let source = ASYNCIFY_MODULE.replace(
            r#"(func (export "asyncify_stop_unwind"))"#,
            r#"(global (export "asyncify_stop_unwind") i32 (i32.const 0))"#,
        );
        let module = Module::new(&store, wat::parse_str(source).unwrap()).unwrap();
        assert!(instrumented(&module));
        let instance = Instance::new(&mut store, &module, &wasmer::Imports::new()).unwrap();
        let memory = instance.exports.get_memory("memory").unwrap().clone();
        assert!(matches!(
            Asyncify::new(&instance, &mut store, memory),
            Err(wasmer::ExportError::IncompatibleType)
        ));
    }

    #[cfg(feature = "native-invocation")]
    fn entry_fixture() -> (
        wasmer::Store,
        crate::HostEnvironment<crate::process::tests::Recorder>,
        Instance,
    ) {
        use crate::Abi;
        let mut store = wasmer::Store::default();
        let environment = crate::HostEnvironment::new(
            &mut store.as_store_mut(),
            Arc::new(crate::process::tests::Recorder::default()),
            TaskId(1),
            Arc::new(crate::process::tests::NoThreads),
            Arc::new(crate::Abis::wasixv2()),
        );
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
            (memory (export "memory") 1)
            (global (export "__stack_pointer") (mut i32) (i32.const 1024))
            (func (export "asyncify_start_unwind") (param i32))
            (func (export "asyncify_stop_unwind"))
            (func (export "asyncify_start_rewind") (param i32))
            (func (export "asyncify_stop_rewind"))
            (func (export "_start"))
            (func (export "leaf") (result i32) i32.const 42))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let instance = Instance::new(&mut store, &module, &wasmer::Imports::new()).unwrap();
        let binding = crate::Wasixv2
            .bind(
                &instance,
                &mut store.as_store_mut(),
                TaskId(1),
                crate::Role::Process,
            )
            .unwrap();
        environment
            .initialize(&mut store.as_store_mut(), &instance, binding)
            .unwrap();
        (store, environment, instance)
    }

    // This component probe isolates binding/token checks. Real CAPI owner
    // authorization is exercised by the native actual-request control.
    #[cfg(feature = "native-invocation")]
    fn component_authorize(
        _: Option<Weak<dyn Any>>,
        _: &HostEntryToken,
        _: usize,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }

    #[cfg(feature = "native-invocation")]
    fn unexpected_entry_factory(
        _: Function,
        _: SharedStore,
        _: Vec<Value>,
        _: Option<Weak<dyn Any>>,
        _: HostEntryToken,
        _: usize,
    ) -> HostEntryFuture {
        Box::pin(async { Err(RuntimeError::new("unexpected observed root factory")) })
    }

    #[cfg(feature = "native-invocation")]
    #[cfg(feature = "sys")]
    #[test]
    fn captured_entry_snapshot_rejects_replaced_and_same_binding_successor_scopes() {
        use crate::Abi;
        type Recorder = crate::process::tests::Recorder;
        let (mut raw, environment, original) = entry_fixture();
        let _generation = wasmer::sys::NativeInvocationScope::bind(&mut raw).unwrap();
        let saved = Rc::new(std::cell::RefCell::new(None));
        let capture = saved.clone();
        let factory = Function::new_typed_with_env_async_captured(
            &mut raw,
            environment.environment(),
            move |env: AsyncFunctionEnvMut<ExecEnv<Recorder>>| {
                *capture.borrow_mut() = Some(env.downgrade().unwrap());
                async { Ok::<(), RuntimeError>(()) }
            },
            capture_host_entry::<Recorder>,
        );
        let plain_module = Module::new(
            &raw,
            wat::parse_str(
                r#"(module
            (memory (export "memory") 1)
            (func (export "_start")) (func (export "leaf") (result i32) i32.const 42))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let plain = Instance::new(&mut raw, &plain_module, &wasmer::Imports::new()).unwrap();
        let cap = raw.into_shared();
        let a = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(a.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        futures::executor::block_on(factory.call_async(&cap, vec![])).unwrap();
        let original_handle = saved.borrow_mut().take().unwrap();
        let mut old = original_handle.upgrade().unwrap();
        let snapshot = old.native_import_snapshot().unwrap();
        assert!(Arc::ptr_eq(
            &snapshot,
            &old.as_mut().native_import_snapshot().unwrap()
        ));
        assert!(Arc::ptr_eq(
            &snapshot,
            &original_handle
                .clone()
                .upgrade()
                .unwrap()
                .native_import_snapshot()
                .unwrap()
        ));

        // Same ABI, fresh B token. A's weak binding still matches, so the exact
        // active token check must prevent A from growing memory/mutating B.
        futures::executor::block_on(a.finish(|action| action()));
        let b = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(b.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        let error =
            futures::executor::block_on(unwind(&old, Request::Save { slot: 64 })).unwrap_err();
        assert_eq!(
            error.message(),
            "native import belongs to an inactive entry scope"
        );
        futures::executor::block_on(async {
            let store = cap.read_lock().await;
            let data = environment.environment().as_ref(&store);
            let state = data.asyncify.as_ref().unwrap();
            assert_eq!(state.depth, 1);
            assert!(state.unwinding.is_none());
            assert_eq!(
                data.memory.as_ref().unwrap().view(&store).data_size(),
                65536
            );
        });
        futures::executor::block_on(b.finish(|action| action()));

        // A genuinely unfinished entry then a public image replacement with no
        // asyncify. New factory B gets None; old factory A forever retains SomeA.
        let a = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(a.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        futures::executor::block_on(factory.call_async(&cap, vec![])).unwrap();
        let old = saved.borrow_mut().take().unwrap().upgrade().unwrap();
        futures::executor::block_on(async {
            let mut store = cap.write_lock().await;
            let binding = crate::Wasixv2
                .bind(
                    &plain,
                    &mut store.as_store_mut(),
                    TaskId(1),
                    crate::Role::Process,
                )
                .unwrap();
            environment
                .initialize(&mut store.as_store_mut(), &plain, binding)
                .unwrap();
        });
        futures::executor::block_on(factory.call_async(&cap, vec![])).unwrap();
        let fresh = saved.borrow_mut().take().unwrap().upgrade().unwrap();
        assert!(fresh.native_import_snapshot().is_none());
        assert_eq!(
            futures::executor::block_on(crate::call_guest(
                &fresh,
                plain.exports.get_function("leaf").unwrap(),
                &[]
            ))
            .unwrap()
            .as_ref(),
            &[Value::I32(42)]
        );
        let error =
            futures::executor::block_on(unwind(&old, Request::Save { slot: 64 })).unwrap_err();
        assert_eq!(
            error.message(),
            "native import belongs to a replaced entry binding"
        );
        futures::executor::block_on(a.finish(|action| action()));
        assert!(fresh.native_import_snapshot().is_none());

        // Reinitialize back to an instrumented image. Old A cleanup cannot clear
        // B's new active token or reset B's depth in the replacement binding.
        let a = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(a.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        futures::executor::block_on(async {
            let mut store = cap.write_lock().await;
            let binding = crate::Wasixv2
                .bind(
                    &original,
                    &mut store.as_store_mut(),
                    TaskId(1),
                    crate::Role::Process,
                )
                .unwrap();
            environment
                .initialize(&mut store.as_store_mut(), &original, binding)
                .unwrap();
        });
        let b = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(b.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        futures::executor::block_on(a.finish(|action| action()));
        futures::executor::block_on(async {
            let store = cap.read_lock().await;
            let state = environment
                .environment()
                .as_ref(&store)
                .asyncify
                .as_ref()
                .unwrap();
            assert_eq!(state.depth, 1);
            assert!(state.entry_hook.as_ref().unwrap().token.same(&b.token));
        });
        futures::executor::block_on(b.finish(|action| action()));
    }

    #[cfg(feature = "native-invocation")]
    #[cfg(feature = "sys")]
    #[test]
    fn finite_entry_reset_disposes_each_actual_tag_at_its_original_catch() {
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        struct TagDrop {
            name: &'static str,
            drops: Arc<AtomicUsize>,
            order: Arc<Mutex<Vec<&'static str>>>,
        }
        impl Drop for TagDrop {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::SeqCst);
                self.order.lock().unwrap().push(self.name);
                std::panic::panic_any(self.name);
            }
        }
        let (mut raw, environment, _) = entry_fixture();
        let _generation = wasmer::sys::NativeInvocationScope::bind(&mut raw).unwrap();
        let cap = raw.into_shared();
        let scope = HostEntryCleanup::new(vec![environment.clone()], cap.store());
        futures::executor::block_on(scope.enter(unexpected_entry_factory, component_authorize))
            .unwrap();
        let drops = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        futures::executor::block_on(async {
            let mut store = cap.write_lock().await;
            let state = environment
                .environment()
                .as_mut(&mut store)
                .asyncify
                .as_mut()
                .unwrap();
            state.unwinding = Some(Request::Fork {
                child: TaskId(2),
                shared: vec![],
                wiped: vec![],
                tag: Arc::new(TagDrop {
                    name: "request-I",
                    drops: drops.clone(),
                    order: order.clone(),
                }),
            });
            state.resume = Some(Resume::Forked {
                child: None,
                tag: Arc::new(TagDrop {
                    name: "resume-Q",
                    drops: drops.clone(),
                    order: order.clone(),
                }),
            });
            // Nested abandoned levels are owned by this exact entry reset.
            state.depth = 2;
        });
        let mut first = None;
        futures::executor::block_on(scope.finish(|action| {
            if let Err(exact) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
                // Record the ORIGINAL catch before attempting the next action.
                order.lock().unwrap().push("caught");
                if first.is_none() {
                    first = Some(exact);
                } else {
                    drop(exact);
                }
            }
        }));
        assert_eq!(first.unwrap().downcast_ref::<&str>(), Some(&"request-I"));
        assert_eq!(drops.load(Ordering::SeqCst), 2);
        assert_eq!(
            *order.lock().unwrap(),
            ["request-I", "caught", "resume-Q", "caught"]
        );
        assert!(scope.finished.get());
        futures::executor::block_on(async {
            let store = cap.read_lock().await;
            let state = environment
                .environment()
                .as_ref(&store)
                .asyncify
                .as_ref()
                .unwrap();
            assert_eq!(state.depth, 0);
            assert!(
                state.entry_hook.is_none() && state.unwinding.is_none() && state.resume.is_none()
            );
        });
    }

    fn saved(slot: u32, stack_pointer: i32, len: usize) -> Saved {
        Saved {
            id: StackId {
                slot,
                generation: 1,
                level: 1,
            },
            data: vec![0; len],
            stack_pointer: Value::I32(stack_pointer),
        }
    }

    #[test]
    fn a_save_from_an_outer_frame_outlives_nested_saves_of_its_slot() {
        // bash's return_catch: the jmp_buf is copied aside and set again in a nested frame,
        // deeper on the shadow stack or, without a frame of its own there, with more unwound.
        let outer = saved(0x100, 0x8000, 64);
        assert!(!outer.dead_after(0x100, 0x7f00, 64));
        assert!(!outer.dead_after(0x100, 0x8000, 96));
    }

    #[test]
    fn a_save_dies_once_its_frame_was_popped() {
        let inner = saved(0x100, 0x7f00, 96);
        assert!(inner.dead_after(0x200, 0x8000, 64));
    }

    #[test]
    fn running_setjmp_again_replaces_the_save() {
        let first = saved(0x100, 0x8000, 64);
        assert!(first.dead_after(0x100, 0x8000, 64));
        // Another jmp_buf set from the same frame does not.
        assert!(!first.dead_after(0x200, 0x8000, 64));
    }

    /// asyncify's exports, with `run` calling an import that asks to save the stack and then
    /// trapping where an instrumented guest would unwind, as one whose unwound stack does not
    /// fit the buffer does.
    const TRAP_WHILE_UNWINDING: &str = r#"
      (module
        (import "test" "save" (func $save))
        (memory (export "memory") 1)
        (global $state (mut i32) (i32.const 0))
        (global (export "__stack_pointer") (mut i32) (i32.const 1024))
        (func (export "asyncify_start_unwind") (param i32) (global.set $state (i32.const 1)))
        (func (export "asyncify_stop_unwind") (global.set $state (i32.const 0)))
        (func (export "asyncify_start_rewind") (param i32) (global.set $state (i32.const 2)))
        (func (export "asyncify_stop_rewind") (global.set $state (i32.const 0)))
        (func (export "run")
          (call $save)
          (if (i32.eq (global.get $state) (i32.const 1)) (then unreachable))))
    "#;

    struct NoSpawn;

    impl crate::process::Spawn for NoSpawn {
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        fn start_committed(
            &self,
            _: crate::PreinstalledTerminalCustody,
            _: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
            _: Arc<crate::process::Handoff>,
        ) -> Result<crate::OwnedEntryWaiter, crate::ExecError> {
            unreachable!("the test starts no image")
        }
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        fn retire_committed(
            &self,
            _: crate::PreinstalledTerminalCustody,
            _: Arc<crate::process::Handoff>,
        ) -> wlk_host::LocalFuture<'static, ()> {
            unreachable!("the test retires no image")
        }
        fn spawn(&self, _: TaskId, _: crate::process::ExecImage) {
            unreachable!("the test spawns nothing")
        }
        fn fork(&self, _: TaskId, _: ForkImage) {
            unreachable!("the test forks nothing")
        }
        fn take_over(
            &self,
            _: TaskId,
            _: crate::process::ExecImage,
            _: Arc<crate::process::Handoff>,
        ) {
            unreachable!("the test starts no image")
        }
    }

    async fn save(cx: &mut AsyncEnv<ExecEnv<()>>) -> Result<(), RuntimeError> {
        unwind(&ImportEnv::new(cx), Request::Save { slot: 0 }).await
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn restore_rewinds_while_pending_error_custody_shares_the_runtime_error() {
        let mut store = wasmer::Store::default();
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
          (memory (export "memory") 17)
          (global (export "__stack_pointer") (mut i32) (i32.const 1024))
          (global $rewinds (export "rewinds") (mut i32) (i32.const 0))
          (func (export "asyncify_start_unwind") (param i32))
          (func (export "asyncify_stop_unwind"))
          (func (export "asyncify_start_rewind") (param i32)
            (global.set $rewinds (i32.add (global.get $rewinds) (i32.const 1))))
          (func (export "asyncify_stop_rewind")))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let instance = Instance::new(&mut store, &module, &wasmer::Imports::new()).unwrap();
        let mut data = ExecEnv::new(
            Arc::new(crate::process::tests::Recorder::default()),
            TaskId(1),
            crate::process::ProcExports::new(Arc::new(NoSpawn), Arc::default()),
            Arc::new(crate::cputime::tests::Clocks::default()),
        );
        let memory = instance.exports.get_memory("memory").unwrap().clone();
        data.memory = Some(memory.clone());
        let mut asyncify = Asyncify::new(&instance, &mut store, memory)
            .unwrap()
            .unwrap();
        asyncify.buffer = Some(4096);
        asyncify.depth = 1;
        data.asyncify = Some(asyncify);
        let env = FunctionEnv::new(&mut store, data);
        let error = RuntimeError::user(Box::new(Restore {
            saved: Arc::new(saved(128, 8192, 16)),
            val: 19,
        }));
        let custody = crate::contexts::PendingError::new(None, Some(&error));
        let store = store.into_shared();
        let cx = Outside {
            env: &env,
            store: &store,
        };
        let result = futures::executor::block_on(settle(&cx, 1, None, &[], Err(error)));
        assert!(
            matches!(result, Ok(None)),
            "the shared restore must reach its saved level"
        );
        cx.slice(|mut env| {
            assert!(matches!(
                env.data().asyncify.as_ref().unwrap().resume.as_ref(),
                Some(Resume::Restored(19))
            ));
            let global = |name: &str| instance.exports.get_global(name).unwrap().clone();
            assert_eq!(global("rewinds").get(&mut env).unwrap_i32(), 1);
            assert_eq!(global("__stack_pointer").get(&mut env).unwrap_i32(), 8192);
        })
        .unwrap();
        drop(custody);
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn a_level_that_fails_while_unwinding_leaves_the_instance_still() {
        let mut store = wasmer::Store::default();
        let module = Module::new(&store, wat::parse_str(TRAP_WHILE_UNWINDING).unwrap()).unwrap();
        let env = FunctionEnv::new(&mut store, bare_env());
        let imports = wasmer::imports! {
            "test" => { "save" => Function::new_typed_async(&mut store, &env, save) },
        };
        let instance = Instance::new(&mut store, &module, &imports).unwrap();
        let memory = instance.exports.get_memory("memory").unwrap().clone();
        let asyncify = Asyncify::new(&instance, &mut store, memory.clone()).unwrap();
        assert!(asyncify.is_some(), "the module looks instrumented");
        let data = env.as_mut(&mut store);
        data.memory = Some(memory);
        data.asyncify = asyncify;
        let run = instance.exports.get_function("run").unwrap().clone();

        let store = store.into_shared();
        let cx = Outside {
            env: &env,
            store: &store,
        };
        let result = futures::executor::block_on(call(&cx, None, &run, &[]));
        assert!(result.is_err(), "the guest trapped");
        let moving = futures::executor::block_on(cx.with(|env, _| {
            let asyncify = env.asyncify.as_ref()?;
            Some(asyncify.unwinding.is_some() || asyncify.resume.is_some())
        }))
        .unwrap();
        assert_eq!(moving, Some(false));
    }

    /// The environment of an instance that has no memory, ABI or asyncify state yet.
    fn bare_env() -> ExecEnv<()> {
        ExecEnv {
            syscalls: Arc::new(()),
            guest: Arc::default(),
            kick: None,
            host: Arc::new(crate::cputime::tests::Clocks::default()),
            imports: wasmer::Imports::new(),
            abi_imports: None,
            hooks: None,
            loader: Arc::new(crate::Compile),
            cleanup: None,
            task: TaskId(1),
            work: Arc::new(wlk_syscalls::WorkFlag::always()),
            memory: None,
            low_guard: 0,
            main_stack: 0..0,
            layout: None,
            read_only: Arc::default(),
            base: None,
            page_access: None,
            stack_pointer: None,
            abi: None,
            guest_entries: wlk_syscalls::GuestEntries::ALL,
            threads: None,
            contexts: Default::default(),
            contexts_supported: true,
            vfork_tls_bases: Vec::new(),
            signal_deliveries: Default::default(),
            proc: crate::process::ProcExports::new(Arc::new(NoSpawn), Arc::default()),
            asyncify: None,
            fork_payload: None,
            cpu: crate::cputime::CpuSample::new(
                Arc::new(crate::cputime::tests::Clocks::default()),
                Arc::new(wlk_syscalls::CpuAccount::detached()),
            ),
        }
    }

    const WAITING_CALL: &str = r#"(module
        (import "test" "outer" (func $outer (result i32)))
        (import "test" "wait" (func $wait))
        (func (export "run") (result i32) (call $outer))
        (func (export "inner") (call $wait)))
    "#;

    thread_local! {
        /// The guest function that `outer` calls, which an import cannot get from its guest.
        static INNER: std::cell::RefCell<Option<Function>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Pending once, so that the guest call it is made from waits.
    async fn wait(_: &mut AsyncEnv<ExecEnv<()>>) -> Result<(), RuntimeError> {
        let mut waited = false;
        std::future::poll_fn(|cx| {
            if std::mem::replace(&mut waited, true) {
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        })
        .await;
        Ok(())
    }

    const FIRST_CALL_RETURNED: i32 = 1;
    const SLICE_RAN_WHILE_IT_WAITED: i32 = 2;
    const SECOND_CALL_REFUSED: i32 = 4;

    /// Calls the guest and, while that call waits, takes a slice and tries a second call.
    async fn outer(cx: &mut AsyncEnv<ExecEnv<()>>) -> Result<i32, RuntimeError> {
        let env = ImportEnv::new(cx);
        let inner = INNER.with(|inner| inner.borrow().clone().expect("the test sets it"));
        let waiting = Cell::new(false);
        let first = async {
            waiting.set(true);
            let result = env.call(&inner, &[]).await;
            waiting.set(false);
            result
        };
        let slice = async { waiting.get() && env.with(|env| env.data().task == TaskId(1)) };
        let second = env.call(&inner, &[]);
        let (first, slice, second) = futures::join!(first, slice, second);
        let refused = second
            .is_err_and(|error| error.message() == "an import makes one guest call at a time");
        Ok(i32::from(first.is_ok()) * FIRST_CALL_RETURNED
            + i32::from(slice) * SLICE_RAN_WHILE_IT_WAITED
            + i32::from(refused) * SECOND_CALL_REFUSED)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_import_reaches_its_instance_while_its_guest_call_waits() {
        let mut store = wasmer::Store::default();
        let module = Module::new(&store, wat::parse_str(WAITING_CALL).unwrap()).unwrap();
        let env = FunctionEnv::new(&mut store, bare_env());
        let imports = wasmer::imports! {
            "test" => {
                "outer" => Function::new_typed_async(&mut store, &env, outer),
                "wait" => Function::new_typed_async(&mut store, &env, wait),
            },
        };
        let instance = Instance::new(&mut store, &module, &imports).unwrap();
        let inner = instance.exports.get_function("inner").unwrap().clone();
        INNER.with(|slot| *slot.borrow_mut() = Some(inner));
        let run = instance.exports.get_function("run").unwrap().clone();

        let mut store = store.into_shared();
        let outcome = futures::executor::block_on(run.call_async(&mut store, &[])).unwrap();
        INNER.with(|slot| slot.borrow_mut().take());
        let outcome = outcome[0].unwrap_i32();
        assert_ne!(outcome & FIRST_CALL_RETURNED, 0, "the guest call returns");
        assert_ne!(
            outcome & SLICE_RAN_WHILE_IT_WAITED,
            0,
            "a slice reaches the instance while the guest call waits"
        );
        assert_ne!(
            outcome & SECOND_CALL_REFUSED,
            0,
            "a second guest call is an error, not a second stack"
        );
    }
}
