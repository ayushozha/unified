//! Instance extensions: host bindings that extend whatever instantiates a module.
//!
//! An extension adds its imports before an instance exists, and gets the instance and its memory
//! once it does. It names no runtime: the WASIX v2 machine runs these extensions on every instance
//! it creates, and so can any other embedding.
//!
//! An extension that is made for one command asks its runtime for what goes beyond one instance
//! through a [`CommandScope`]: engines of its own, a call when the command is killed, the stack of
//! its guest threads, and a compiler.

use std::sync::{Arc, OnceLock};

use wasmer::{Engine, Function, Imports, Instance, Memory, Module, RuntimeError, StoreMut};

/// Adds the imports of one host binding to the instances of a runtime. Existing imports must
/// remain unchanged. Each successful preparation returns state belonging to this exact
/// instance and store.
///
/// An extension must not retain an owning store, including indirectly: runtimes retain registered
/// extensions for their declarations, and their stores retain the state the extensions prepared.
pub trait InstanceExtension: Send + Sync + 'static {
    /// Trusted host guarantee for the extension's whole lifetime: neither it nor its
    /// imports change the signatures of existing guest table slots, or expose those
    /// tables to unverified code. Read-only callback lookup is allowed. Tables created
    /// privately by the extension are independent of this guarantee. Unknown bindings
    /// conservatively disable signature caching; this is never a guest assertion.
    fn preserves_table_signatures(&self) -> bool {
        false
    }

    /// Declares the imports the extension provides, for runtimes that admit a module by its
    /// imports or resolve them while linking. This pure declaration stays fixed for the
    /// extension's lifetime.
    fn provides_import(&self, _namespace: &str, _name: &str) -> bool {
        false
    }

    /// Host-only preparation: do not call guest functions or retain borrowed store access.
    /// On failure, the extension must clean up its own partial preparation.
    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError>;
}

impl<T: InstanceExtension + ?Sized> InstanceExtension for Arc<T> {
    fn preserves_table_signatures(&self) -> bool {
        (**self).preserves_table_signatures()
    }

    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        (**self).provides_import(namespace, name)
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        (**self).prepare_imports(module, store, context, imports)
    }
}

/// Owned state paired with one extension's preparation and one actual instance.
pub trait InstanceAttachment: Send + 'static {
    /// Host-only setup once the instance has its memory, before its entry is called. The
    /// engine has run the module's start function by then, as it instantiated the module.
    /// A runtime skips it for an instance without memory.
    /// Deactivation still runs, including after the instance's start traps.
    /// Attachments must not retain an owning store, directly or through another resource:
    /// their store already retains the prepared state.
    fn configure(
        &mut self,
        module: &Module,
        store: &mut StoreMut<'_>,
        instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError>;

    /// Release store-owned roots without guest callbacks. Called where the instance ran,
    /// including after prepare or configure failed; must tolerate partial configuration.
    fn deactivate(&mut self, store: &mut StoreMut<'_>);
}

/// What the runtime that instantiates a module tells its extensions of one instance. Ask it on
/// every call: what it answers can change while the instance runs.
pub trait InstanceContext: Send + Sync + 'static {
    /// The work the runtime has pending for the instance's current thread, such as a signal
    /// or a kill. A binding that blocks outside the runtime returns to the guest once
    /// it is pending, and must not trap. WASIX runs the work at the guest's next system
    /// call, or when the binding lets it in on the way back ([`InstanceContext::system_yield`]):
    /// nothing interrupts a guest between system calls yet (docs/architecture/execution.md#extension-waits).
    fn pending_work(&self, store: &mut StoreMut<'_>) -> Arc<dyn PendingWork>;

    /// The runtime's own yield for the instance, `sched_yield` as the guest would call it: a
    /// function of no parameters that returns an `i32` nobody needs. It is an async import:
    /// call it with `Function::call_async` from an async import of the binding. On its way
    /// back it runs the work pending for the calling thread, as any system call does, so a
    /// guest that waits in the binding again and again, and makes no system call of its own,
    /// still takes its signals and its end. What ends the guest is the [`RuntimeError`] the
    /// call fails with: pass it on as it is. `None` when the runtime has no such function.
    fn system_yield(&self, store: &mut StoreMut<'_>) -> Option<Function> {
        let _ = store;
        None
    }

    /// How far the instance's memory may grow, in bytes, when the runtime limits it below
    /// what the memory declares.
    fn memory_limit(&self, store: &mut StoreMut<'_>) -> Option<u64>;
}

/// Whether a runtime has work pending for one thread of an instance
/// ([`InstanceContext::pending_work`]).
pub trait PendingWork: Send + Sync + 'static {
    fn is_pending(&self) -> bool;
}

/// What an extension reports when the runtime cannot give it what it asked for.
pub type ScopeError = Box<dyn std::error::Error + Send + Sync>;

/// What an extension that is made for one command asks of the runtime that runs the command:
/// every instance of its program, from its start to its end. A runtime hands one to whatever
/// makes the command's extensions, and then reads what they asked for
/// ([`CommandScope::into_requests`]).
///
/// An [`InstanceExtension`] sees one instance at a time. What a binding needs before the first
/// instance exists, or for all of them at once, it asks for here.
#[derive(Default)]
pub struct CommandScope {
    requests: CommandRequests,
}

impl CommandScope {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Gives the command engines of its own: copies of the runtime's, each passed through
    /// `change` before it compiles or instantiates anything. The command then keeps the modules
    /// it compiled to itself. `fingerprint` names the change wherever compiled modules outlive
    /// the command, so that they are not taken for modules of unchanged engines.
    ///
    /// A copy may be another handle of an engine the runtime shares: change what a handle owns,
    /// such as its tunables. Several changes apply in the order they were asked for.
    pub fn configure_engines(
        &mut self,
        fingerprint: impl Into<String>,
        change: impl Fn(&mut Engine) -> Result<(), ScopeError> + Send + Sync + 'static,
    ) {
        self.requests.engines.push(EngineChange {
            fingerprint: fingerprint.into(),
            change: Arc::new(change),
        });
    }

    /// Calls `stop` when the runtime ends the command by force and its program still runs, for
    /// whatever of it a signal does not reach. `stop` may run on any thread, and more than once.
    pub fn on_kill(&mut self, stop: impl Fn() + Send + Sync + 'static) {
        self.requests.kills.push(Arc::new(stop));
    }

    /// Asks for at least `bytes` of stack on every thread that runs the command's guests, for a
    /// binding that runs deep on the guest's own thread. A runtime that cannot choose keeps
    /// its own size.
    pub fn guest_stack_size(&mut self, bytes: usize) {
        let asked = self.requests.guest_stack_size.unwrap_or(0);
        self.requests.guest_stack_size = Some(asked.max(bytes));
    }

    /// Compiles modules as the command's own are compiled: on its engines and through its
    /// module cache. It works once the runtime started the command.
    #[must_use]
    pub fn compiler(&self) -> ModuleCompiler {
        self.requests.compiler.clone()
    }

    /// For the runtime: what the command's extensions asked for.
    #[must_use]
    pub fn into_requests(self) -> CommandRequests {
        self.requests
    }
}

/// What the extensions of one command asked of its runtime ([`CommandScope`]).
#[derive(Default)]
#[non_exhaustive]
pub struct CommandRequests {
    /// The changes to make to each of the command's engines, in order. Empty when the command
    /// runs on the runtime's engines as they are.
    pub engines: Vec<EngineChange>,
    /// What to call when the command is ended by force ([`CommandScope::on_kill`]).
    pub kills: Vec<Arc<dyn Fn() + Send + Sync>>,
    /// The least stack the command's guest threads need, in bytes.
    pub guest_stack_size: Option<usize>,
    /// What the extensions compile modules with. The runtime binds it
    /// ([`ModuleCompiler::bind`]) before the command's first instance exists.
    pub compiler: ModuleCompiler,
}

type ChangeEngine = dyn Fn(&mut Engine) -> Result<(), ScopeError> + Send + Sync;

/// One change to a command's engines ([`CommandScope::configure_engines`]).
#[derive(Clone)]
pub struct EngineChange {
    fingerprint: String,
    change: Arc<ChangeEngine>,
}

impl EngineChange {
    /// Names the change in the key of a compiled module.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Makes the change to `engine`.
    ///
    /// # Errors
    ///
    /// Whatever the extension reports, such as an engine it cannot change.
    pub fn apply(&self, engine: &mut Engine) -> Result<(), ScopeError> {
        (self.change)(engine)
    }
}

type Compile = dyn Fn(&[u8]) -> Result<Module, ScopeError> + Send + Sync;

/// Compiles modules for the extensions of one command ([`CommandScope::compiler`]).
#[derive(Clone, Default)]
pub struct ModuleCompiler(Arc<OnceLock<Box<Compile>>>);

impl ModuleCompiler {
    /// Compiles `wasm`.
    ///
    /// # Errors
    ///
    /// The runtime's error, or that the runtime has not started the command or compiles nothing
    /// for its extensions.
    pub fn compile(&self, wasm: &[u8]) -> Result<Module, ScopeError> {
        match self.0.get() {
            Some(compile) => compile(wasm),
            None => Err("the runtime gave this command's extensions no compiler".into()),
        }
    }

    /// For the runtime: compiles with `compile` from now on. The first call wins.
    pub fn bind(
        &self,
        compile: impl Fn(&[u8]) -> Result<Module, ScopeError> + Send + Sync + 'static,
    ) {
        let _ = self.0.set(Box::new(compile));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_keeps_what_its_extensions_asked_for() {
        let mut scope = CommandScope::new();
        scope.configure_engines("first", |_| Ok(()));
        scope.configure_engines("second", |_| Err("refused".into()));
        scope.on_kill(|| {});
        scope.guest_stack_size(4096);
        scope.guest_stack_size(1024);
        let compiler = scope.compiler();
        assert!(compiler.compile(b"").is_err());

        let requests = scope.into_requests();
        let fingerprints: Vec<_> = requests
            .engines
            .iter()
            .map(EngineChange::fingerprint)
            .collect();
        assert_eq!(fingerprints, ["first", "second"]);
        assert_eq!(requests.kills.len(), 1);
        assert_eq!(requests.guest_stack_size, Some(4096));

        // The handle an extension took compiles with what the runtime binds afterwards.
        requests.compiler.bind(|_| Err("bound".into()));
        assert_eq!(compiler.compile(b"").unwrap_err().to_string(), "bound");
    }

    #[test]
    fn a_scope_nothing_asked_of_asks_for_nothing() {
        let requests = CommandScope::new().into_requests();
        assert!(requests.engines.is_empty());
        assert!(requests.kills.is_empty());
        assert_eq!(requests.guest_stack_size, None);
    }
}
