//! Native Wasmer environments with isolated branches and transactional calls.
//!
//! One compiled program owns a warm executor. Worlds keep independent saved
//! states and serialize calls on that executor. For parallel execution compile
//! one program per worker. Only numeric, import-free modules are supported.

use std::sync::{Arc, Mutex};
use wasmer::{
    Engine, Instance, MemoryStyle, Module, Pages, Store, WorldExecutor, WorldSlot, imports,
    sys::{BaseTunables, CompilerConfig, Cranelift, EngineBuilder, NativeEngineExt},
};
use wasmer_middlewares::{
    Metering,
    metering::{MeteringPoints, get_remaining_points, set_remaining_points},
};

pub use wasmer::Value;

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
    #[error("guest trapped: {0}")]
    Trap(String),
    #[error("cannot restore a snapshot from another program")]
    ForeignSnapshot,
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

struct Runtime {
    executor: Mutex<WorldExecutor>,
    start: Arc<WorldSlot>,
    limits: Limits,
}

/// A compiled program. Clones share the executor, never a world's changes.
#[derive(Clone)]
pub struct Program(Arc<Runtime>);

impl Program {
    /// Compile WebAssembly binary or text. No host imports are provided.
    pub fn compile(source: impl AsRef<[u8]>, limits: Limits) -> Result<Self, Error> {
        let pages = Pages::try_from_pages(limits.pages)
            .map_err(|_| Error::Config("page count exceeds wasm32"))?;
        if limits.fuel == 0 || pages == Pages::ZERO {
            return Err(Error::Config("fuel and pages must be positive"));
        }
        let mut compiler = Cranelift::default();
        compiler.push_middleware(Arc::new(Metering::new(limits.fuel, |_| 1)));
        let mut engine: Engine = EngineBuilder::new(compiler).into();
        engine.set_tunables(
            BaseTunables::new()
                .with_memory_style(MemoryStyle::Dynamic {
                    offset_guard_size: 0,
                })
                .with_cow_memory(pages),
        );
        let mut store = Store::new(engine);
        let module =
            Module::new(&store, source.as_ref()).map_err(|e| Error::Module(e.to_string()))?;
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
        let instance = Instance::new(&mut store, &module, &imports! {})
            .map_err(|e| Error::Module(e.to_string()))?;
        let executor =
            WorldExecutor::from_single_instance(store, instance).map_err(Error::State)?;
        let start = Arc::new(executor.checkpoint_slot(()).map_err(Error::State)?);
        Ok(Self(Arc::new(Runtime {
            executor: Mutex::new(executor),
            start,
            limits,
        })))
    }

    /// Start at the original, untouched module image.
    pub fn create(&self) -> World {
        World {
            program: self.clone(),
            image: self.0.start.clone(),
        }
    }
}

/// A process-local, immutable checkpoint. Only its originating program may mount it.
#[derive(Clone)]
pub struct Snapshot {
    program: Program,
    image: Arc<WorldSlot>,
}

/// A branch with its own committed memory and mutable globals.
pub struct World {
    program: Program,
    image: Arc<WorldSlot>,
}

impl World {
    /// Run a numeric export. A trap or fuel failure discards all guest changes.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Box<[Value]>, Error> {
        let runtime = &self.program.0;
        let mut exec = runtime
            .executor
            .lock()
            .map_err(|_| Error::State("worker poisoned".into()))?;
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
        set_remaining_points(store, instance, runtime.limits.fuel);
        let result = function.call(store, args).map_err(|trap| {
            match get_remaining_points(store, instance) {
                MeteringPoints::Exhausted => Error::Exhausted,
                _ => Error::Trap(trap.to_string()),
            }
        })?;
        self.image = Arc::new(exec.checkpoint_slot(()).map_err(Error::State)?);
        Ok(result)
    }

    /// Take a cheap handle to the current immutable checkpoint.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            program: self.program.clone(),
            image: self.image.clone(),
        }
    }

    /// Create an independent branch without compiling or instantiating again.
    pub fn fork(&self) -> Self {
        Self {
            program: self.program.clone(),
            image: self.image.clone(),
        }
    }

    /// Select a previous state, including its memory length and private globals.
    pub fn rewind(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.program.0, &snapshot.program.0) {
            return Err(Error::ForeignSnapshot);
        }
        self.image = snapshot.image.clone();
        Ok(())
    }

    /// Return to the original program state.
    pub fn reset(&mut self) {
        self.image = self.program.0.start.clone();
    }

    /// Currently committed WebAssembly pages.
    pub fn pages(&self) -> u32 {
        self.image.used_pages().pages()
    }
}
