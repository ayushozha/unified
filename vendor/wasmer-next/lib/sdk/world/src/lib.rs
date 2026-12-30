#![doc = include_str!("../README.md")]

//! Native Wasmer environments with isolated branches and transactional calls.
//!
//! Threads share compiled code and committed images. Each worker thread
//! holds at most one warm executor and never transfers its Store to a peer.
//! Only numeric calls on import-free modules are supported.

use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use wasmer::{
    Engine, Instance, MemoryStyle, Module, Pages, Store, TrapCode, WorldExecutor, WorldSlot,
    imports,
    sys::{BaseTunables, Cranelift, EngineBuilder, NativeEngineExt},
};
mod reactor;
pub use reactor::{Reactor, ReactorReply, ReactorSession};
mod deadline;
use deadline::Watchdog;
mod admission;
pub use admission::{BatchPriority, PoolAdmission};
mod batch;
mod budget;
pub use budget::AgentBudget;
mod events;
pub use events::{Command, Event, EventQueue, EventTiming, Outcome, TimedEvent, TimedOutcome};
mod parity;
mod persistence;
#[cfg(feature = "receipts")]
pub mod receipt;
pub use persistence::{Checkpointed, SuspendedWorld, TransitionError};
mod stream;
pub use stream::DuplexStream;
mod ring;
pub use batch::{MAX_BATCH_SIZE, Pool, WorkerPlacement};
pub use parity::{MAX_EPISODE_BYTES, Mismatch, ParityReport};
pub use ring::{Message, RingPort, SharedRing};
pub use wasmer::{Type, Value};

fn guest_error(trap: wasmer::RuntimeError) -> Error {
    let message = trap.to_string();
    match trap.to_trap() {
        Some(TrapCode::OutOfFuel) => Error::Exhausted,
        Some(TrapCode::HostInterrupt) => Error::Timeout,
        _ => Error::Trap(message),
    }
}

/// A failed call leaves the last committed snapshot intact.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid world configuration: {0}")]
    Config(&'static str),
    #[error("module rejected: {0}")]
    Module(String),
    #[error("unsupported world module: {0}")]
    Unsupported(&'static str),
    #[error("unknown exported function: {0}")]
    Missing(String),
    #[error("expected numeric arguments matching the function signature")]
    Signature,
    #[error("guest exhausted its per-call instruction budget")]
    Exhausted,
    #[error("guest exceeded its wall-clock deadline")]
    Timeout,
    #[error("agent budget: {0}")]
    Budget(&'static str),
    #[error("episode finished, reset or rewind before stepping")]
    ResetRequired,
    #[error("invalid environment result: {0}")]
    Transition(&'static str),
    #[error("guest trapped: {0}")]
    Trap(String),
    #[error("cannot restore a snapshot from another program")]
    ForeignSnapshot,
    #[error("environment {lane}: {source}")]
    Batch { lane: usize, source: Box<Error> },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid checkpoint: {0}")]
    Checkpoint(String),
    #[error("invalid episode on line {run}: {reason}")]
    Record { run: usize, reason: &'static str },
    #[error("world state: {0}")]
    State(String),
}

/// Limits for one module. A WebAssembly page contains 65,536 bytes.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub pages: u32,
    pub fuel: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            pages: 256,
            fuel: 1_000_000,
        }
    }
}

/// Per-invocation numeric limits. The optional deadline applies to guest execution.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorldConfig {
    pub limits: Limits,
    pub timeout: Option<Duration>,
}

struct Runtime {
    identity: [u8; 32],
    engine: Engine,
    module: Module,
    start: Arc<WorldSlot>,
    limits: Limits,
    timeout: Option<Duration>,
}

struct Worker {
    watchdog: Option<Watchdog>,
    owner: Weak<Runtime>,
    exec: WorldExecutor,
}

thread_local! {
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
}

fn instantiate(engine: &Engine, module: &Module) -> Result<WorldExecutor, Error> {
    let mut store = Store::new(engine.clone());
    let instance = Instance::new(&mut store, module, &imports! {})
        .map_err(|e| Error::Module(e.to_string()))?;
    WorldExecutor::from_single_instance(store, instance).map_err(Error::State)
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = WORKER.try_with(|cache| {
            if let Ok(mut worker) = cache.try_borrow_mut()
                && worker
                    .as_ref()
                    .is_some_and(|w| std::ptr::eq(w.owner.as_ptr(), self))
            {
                worker.take();
            }
        });
    }
}

/// A compiled program. Clones share code, never a world's changes.
#[derive(Clone)]
pub struct Program(Arc<Runtime>);

impl Program {
    /// Compile WebAssembly binary or text. No host imports are provided.
    pub fn compile(source: impl AsRef<[u8]>, limits: Limits) -> Result<Self, Error> {
        Self::with_config(
            source,
            WorldConfig {
                limits,
                timeout: None,
            },
        )
    }

    /// Compile with native deterministic fuel and an optional wall-clock deadline.
    pub fn with_config(source: impl AsRef<[u8]>, config: WorldConfig) -> Result<Self, Error> {
        let WorldConfig { limits, timeout } = config;
        if timeout.is_some_and(|d| d.is_zero() || Instant::now().checked_add(d).is_none()) {
            return Err(Error::Config("deadline must be positive and representable"));
        }
        if timeout.is_some() && !cfg!(unix) {
            return Err(Error::Config(
                "wall deadlines require native Unix interruption",
            ));
        }
        if limits.fuel > i64::MAX as u64 {
            return Err(Error::Config("fuel exceeds the native counter"));
        }
        let pages = Pages::try_from_pages(limits.pages)
            .map_err(|_| Error::Config("page count exceeds wasm32"))?;
        if limits.fuel == 0 || pages == Pages::ZERO {
            return Err(Error::Config("fuel and pages must be positive"));
        }
        let mut compiler = Cranelift::default();
        compiler.enable_fuel_metering(true);
        compiler.enable_host_interrupts(timeout.is_some());
        let mut engine: Engine = EngineBuilder::new(compiler).into();
        engine.set_tunables(
            BaseTunables::new()
                .with_memory_style(MemoryStyle::Dynamic {
                    offset_guard_size: 0,
                })
                .with_cow_memory(pages),
        );
        let source = source.as_ref();
        let module = Module::new(&engine, source).map_err(|e| Error::Module(e.to_string()))?;
        let info = module.info();
        if !info.imports.is_empty() || info.start_function.is_some() {
            return Err(Error::Unsupported("host imports and start functions"));
        }
        if !info.tables.is_empty()
            || !info.passive_data.is_empty()
            || !info.passive_elements.is_empty()
        {
            return Err(Error::Unsupported("tables or passive segments"));
        }
        let mut memories = info.memories.values();
        let memory = memories
            .next()
            .ok_or(Error::Unsupported("one exported memory is required"))?;
        if memories.next().is_some() || memory.is_shared() || memory.minimum() > pages {
            return Err(Error::Unsupported(
                "expected one private memory within the page limit",
            ));
        }
        let exec = instantiate(&engine, &module)?;
        let start = Arc::new(exec.checkpoint_slot(()).map_err(Error::State)?);
        let identity = Sha256::new()
            .chain_update(b"wasmer-world-v2")
            .chain_update(timeout.unwrap_or_default().as_nanos().to_le_bytes())
            .chain_update(limits.pages.to_le_bytes())
            .chain_update(limits.fuel.to_le_bytes())
            .chain_update(source)
            .finalize()
            .into();
        let program = Self(Arc::new(Runtime {
            identity,
            engine,
            module,
            start,
            limits,
            timeout,
        }));
        WORKER.with(|cache| {
            cache.replace(Some(Worker {
                watchdog: None,
                owner: Arc::downgrade(&program.0),
                exec,
            }))
        });
        Ok(program)
    }

    /// Start at the original, untouched module image.
    pub fn create(&self) -> World {
        World {
            budget: None,
            program: self.clone(),
            image: self.0.start.clone(),
            episode: Episode::default(),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Episode {
    number: u64,
    done: bool,
}

/// A successful guest transition, with a one-based position in the episode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub observation: i32,
    pub reward: f64,
    pub terminated: bool,
    pub truncated: bool,
    pub number: u64,
}

/// Committed changes since a snapshot, including SDK episode state.
pub struct WorldDiff {
    pub state: wasmer::WorldStateDiff,
    pub episode_before: (u64, bool),
    pub episode_after: (u64, bool),
}

impl WorldDiff {
    /// True only if the guest and the host episode state match.
    pub fn is_identical(&self) -> bool {
        self.episode_before == self.episode_after && self.state.is_identical()
    }
}

/// A process-local, immutable checkpoint. Only its originating program may mount it.
#[derive(Clone)]
pub struct Snapshot {
    program: Program,
    image: Arc<WorldSlot>,
    episode: Episode,
}

impl Snapshot {
    /// Borrow only the initialized memory of this immutable checkpoint.
    pub fn memory(&self) -> &[u8] {
        self.image.memory().as_slice()
    }
}

/// A reusable source and its per-world limits. Build related configurations
/// by cloning the builder before changing individual limits.
#[derive(Clone)]
#[must_use]
pub struct WorldBuilder<S> {
    source: S,
    config: WorldConfig,
}

impl<S: AsRef<[u8]>> WorldBuilder<S> {
    /// Cap linear memory growth in 64 KiB pages.
    pub fn pages(mut self, pages: u32) -> Self {
        self.config.limits.pages = pages;
        self
    }

    /// Set the number of metering points available to each guest call.
    pub fn fuel(mut self, fuel: u64) -> Self {
        self.config.limits.fuel = fuel;
        self
    }

    /// Add a wall-clock backstop for each guest call on native Unix.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = Some(timeout);
        self
    }

    /// Validate and compile once. Use the resulting program to create many worlds.
    pub fn compile(&self) -> Result<Program, Error> {
        Program::with_config(&self.source, self.config)
    }

    /// Compile and create one world.
    pub fn create(&self) -> Result<World, Error> {
        Ok(self.compile()?.create())
    }
}

/// A branch with its own committed memory and mutable globals.
pub struct World {
    budget: Option<AgentBudget>,
    program: Program,
    image: Arc<WorldSlot>,
    episode: Episode,
}

impl World {
    /// Prepare a world from Wasm bytes or WAT source with default limits.
    pub fn builder<S: AsRef<[u8]>>(source: S) -> WorldBuilder<S> {
        WorldBuilder {
            source,
            config: WorldConfig::default(),
        }
    }

    /// Create one world with default limits.
    pub fn create(source: impl AsRef<[u8]>) -> Result<Self, Error> {
        Self::builder(source).create()
    }

    /// Parameter types used by foreign-language bindings to validate values.
    pub fn parameters(&self, name: &str) -> Result<Vec<Type>, Error> {
        self.program
            .0
            .module
            .exports()
            .find_map(|export| {
                if export.name() == name
                    && let wasmer::ExternType::Function(ty) = export.ty()
                {
                    Some(ty.params().to_vec())
                } else {
                    None
                }
            })
            .ok_or_else(|| Error::Missing(name.into()))
    }

    /// Run a numeric export. A trap or fuel failure discards all guest changes.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Box<[Value]>, Error> {
        self.call_inner(name, args, None)
    }

    /// Run a numeric export before a host-supplied monotonic deadline.
    ///
    /// Requires a program compiled with [`WorldBuilder::timeout`]. The fixed
    /// timeout remains an upper bound on guest execution. Pass a deadline
    /// from before queueing to include time spent waiting for a worker.
    /// Late results are discarded. A busy shared budget returns
    /// [`std::io::ErrorKind::WouldBlock`] instead of blocking for credits.
    pub fn call_until(
        &mut self,
        name: &str,
        args: &[Value],
        deadline: Instant,
    ) -> Result<Box<[Value]>, Error> {
        if self.program.0.timeout.is_none() {
            return Err(Error::Config("call deadlines require a configured timeout"));
        }
        if deadline <= Instant::now() {
            return Err(Error::Timeout);
        }
        self.call_inner(name, args, Some(deadline))
    }

    fn call_inner(
        &mut self,
        name: &str,
        args: &[Value],
        cutoff: Option<Instant>,
    ) -> Result<Box<[Value]>, Error> {
        WORKER.with(|cache| {
            let mut worker = cache
                .try_borrow_mut()
                .map_err(|_| Error::State("reentrant call".into()))?;
            let runtime = &self.program.0;
            let active = match worker.as_mut() {
                Some(w) if std::ptr::eq(w.owner.as_ptr(), Arc::as_ptr(runtime)) => w,
                _ => worker.insert(Worker {
                    watchdog: None,
                    owner: Arc::downgrade(runtime),
                    exec: instantiate(&runtime.engine, &runtime.module)?,
                }),
            };
            self.invoke(active, name, args, cutoff)
        })
    }

    fn invoke(
        &mut self,
        worker: &mut Worker,
        name: &str,
        args: &[Value],
        cutoff: Option<Instant>,
    ) -> Result<Box<[Value]>, Error> {
        let exec = &mut worker.exec;
        exec.mount_slot(&self.image).map_err(Error::State)?;
        let (store, instance, _, _, _) = exec.parts_mut();
        let function = instance
            .exports
            .get_function(name)
            .map_err(|_| Error::Missing(name.to_owned()))?;
        let ty = function.ty(store);
        if ty.params().iter().chain(ty.results()).any(|t| !t.is_num())
            || !args.iter().map(Value::ty).eq(ty.params().iter().copied())
        {
            return Err(Error::Signature);
        }
        let limit = self.program.0.timeout;
        if limit.is_some() && worker.watchdog.is_none() {
            worker.watchdog = Some(Watchdog::new(store)?);
        }
        // Reserve work before entering the guest. Never refund a trap: its
        // final basic block may fail before reaching a metering point.
        let mut balance = self
            .budget
            .as_ref()
            .map(|credit| {
                if cutoff.is_some() {
                    credit.try_lock()
                } else {
                    credit.lock()
                }
            })
            .transpose()?;
        let mut granted = self.program.0.limits.fuel;
        if let Some(account) = &mut balance {
            if account.calls == 0 {
                return Err(Error::Budget("call limit reached"));
            }
            if account.fuel == 0 {
                return Err(Error::Budget("fuel limit reached"));
            }
            granted = granted.min(account.fuel);
        }
        let guard = worker
            .watchdog
            .as_ref()
            .zip(limit)
            .map(|(timer, duration)| timer.arm(duration, cutoff))
            .transpose()?;
        if let Some(account) = &mut balance {
            account.fuel -= granted;
            account.calls -= 1;
        }
        store.set_fuel(granted);
        let result = function.call(store, args);
        // A fast return may beat a delayed watchdog. Discard late writes either way.
        if guard.is_some_and(|guard| guard.expired()) {
            return Err(Error::Timeout);
        }
        let result = result.map_err(guest_error)?;
        let remaining = balance
            .as_ref()
            .map(|_| store.remaining_fuel().min(granted));
        let image = exec.checkpoint_slot(()).map(Arc::new).map_err(Error::State);
        if cutoff.is_some_and(|end| Instant::now() >= end) {
            return Err(Error::Timeout);
        }
        if let Some((mut account, unspent)) = balance.zip(remaining) {
            account.fuel += unspent;
        }
        self.image = image?;
        Ok(result)
    }

    /// Start a fresh episode through the guest's reset(i64) -> i32 function.
    /// A failing reset leaves the current episode intact.
    pub fn reset_episode(&mut self, seed: u64) -> Result<i32, Error> {
        let mut next = self.fork();
        next.reset();
        let result = next.call("reset", &[Value::I64(seed as i64)])?;
        let [Value::I32(observation)] = &*result else {
            return Err(Error::Transition("reset must return one i32"));
        };
        *self = next;
        Ok(*observation)
    }

    /// Run the scalar step protocol and commit only a validated transition.
    pub fn step(&mut self, action: i32) -> Result<Step, Error> {
        if self.episode.done {
            return Err(Error::ResetRequired);
        }
        let number = self
            .episode
            .number
            .checked_add(1)
            .ok_or(Error::Transition("episode counter overflow"))?;
        let mut next = self.fork();
        let values = next.call("step", &[Value::I32(action)])?;
        let [
            Value::I32(obs),
            Value::F64(reward),
            Value::I32(terminated),
            Value::I32(truncated),
        ] = &*values
        else {
            return Err(Error::Transition("step must return i32, f64, i32, i32"));
        };
        if !reward.is_finite() || !matches!(terminated, 0 | 1) || !matches!(truncated, 0 | 1) {
            return Err(Error::Transition(
                "reward must be finite and flags must be zero or one",
            ));
        }
        let step = Step {
            observation: *obs,
            reward: *reward,
            terminated: *terminated != 0,
            truncated: *truncated != 0,
            number,
        };
        next.episode = Episode {
            number,
            done: step.terminated || step.truncated,
        };
        *self = next;
        Ok(step)
    }

    /// Compare a checkpoint with the current branch without running any guest code.
    pub fn diff(&self, before: &Snapshot) -> Result<WorldDiff, Error> {
        if !Arc::ptr_eq(&self.program.0, &before.program.0) {
            return Err(Error::ForeignSnapshot);
        }
        Ok(WorldDiff {
            state: before.image.diff_inspect(&self.image, None, None),
            episode_before: (before.episode.number, before.episode.done),
            episode_after: self.episode(),
        })
    }

    /// Take a cheap handle to the current immutable checkpoint.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            program: self.program.clone(),
            image: self.image.clone(),
            episode: self.episode,
        }
    }

    /// Create an independent branch without compiling or instantiating again.
    pub fn fork(&self) -> Self {
        Self {
            budget: self.budget.clone(),
            program: self.program.clone(),
            image: self.image.clone(),
            episode: self.episode,
        }
    }

    /// Select a previous state, including its memory length and private globals.
    pub fn rewind(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.program.0, &snapshot.program.0) {
            return Err(Error::ForeignSnapshot);
        }
        self.image = snapshot.image.clone();
        self.episode = snapshot.episode;
        Ok(())
    }

    /// Return to the original program state.
    pub fn reset(&mut self) {
        self.image = self.program.0.start.clone();
        self.episode = Episode::default();
    }

    /// Current episode position and whether reset is required.
    pub fn episode(&self) -> (u64, bool) {
        (self.episode.number, self.episode.done)
    }

    /// Currently committed WebAssembly pages.
    pub fn pages(&self) -> u32 {
        self.image.used_pages().pages()
    }
}
