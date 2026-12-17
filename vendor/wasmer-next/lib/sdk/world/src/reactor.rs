//! An isolated request/response guest with one warm executor and lazy saves.
use super::{Error, Limits, Watchdog, guest_error, instantiate};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, Weak},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};
use wasmer::{
    Engine, Memory, MemoryStyle, Module, Pages, TypedFunction, WorldExecutor, WorldSlot,
    sys::{BaseTunables, Cranelift, EngineBuilder, NativeEngineExt},
};

const MAX_MODULE: usize = 8 << 20;
const MAX_TABLE: u32 = 8192;
const MAX_MESSAGE: usize = 65536;
const INIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Immutable boot image. Threads share the program, never a Store.
#[derive(Clone)]
pub struct Reactor(Arc<Template>);

struct Template {
    engine: Engine,
    module: Module,
    initial: WorldSlot,
    offsets: [u64; 3],
    fuel: u64,
}

thread_local! {
    static LANE: RefCell<Option<Lane>> = const { RefCell::new(None) };
}

impl Drop for Template {
    fn drop(&mut self) {
        let _ = LANE.try_with(|cell| {
            if let Ok(mut lane) = cell.try_borrow_mut()
                && lane
                    .as_ref()
                    .is_some_and(|x| std::ptr::eq(x.owner.as_ptr(), self))
            {
                lane.take();
            }
        });
    }
}

type Image = Mutex<Option<WorldSlot>>;

/// A session owns its state, either mounted on the lane or in a private image.
pub struct ReactorSession {
    program: Reactor,
    thread: ThreadId,
    image: Arc<Image>,
    closed: bool,
}

/// Both channels are copied out before a different session can run.
#[derive(Debug)]
pub struct ReactorReply {
    pub output: Vec<u8>,
    pub value: Vec<u8>,
}

struct Lane {
    timer: Watchdog,
    exec: WorldExecutor,
    memory: Memory,
    run: TypedFunction<(i32, i32), i64>,
    owner: Weak<Template>,
    current: Weak<Image>,
}

fn validate(module: &Module, pages: Pages) -> Result<(), Error> {
    let info = module.info();
    if !info.imports.is_empty()
        || info.start_function.is_some()
        || !info.passive_data.is_empty()
        || !info.passive_elements.is_empty()
        || info.globals.values().any(|g| g.ty.is_ref())
    {
        return Err(Error::Unsupported(
            "reactors require private state and explicit boot",
        ));
    }
    let mut memories = info.memories.values();
    let memory = memories
        .next()
        .ok_or(Error::Unsupported("missing reactor memory"))?;
    if memories.next().is_some()
        || memory.is_shared()
        || memory.minimum() > pages
        || memory.maximum().is_none_or(|n| n > pages)
    {
        return Err(Error::Unsupported(
            "expected a single bounded private memory",
        ));
    }
    if info.tables.len() > 1
        || info
            .tables
            .values()
            .any(|t| !t.is_fixed_funcref_table() || t.minimum() > MAX_TABLE)
    {
        return Err(Error::Unsupported(
            "expected at most one fixed funcref table",
        ));
    }
    Ok(())
}

impl Reactor {
    /// Compile an import-free guest, execute its initialization under limits
    /// and checkpoint the resulting memory, globals and function references.
    pub fn compile(source: &[u8], limits: Limits) -> Result<Self, Error> {
        if source.len() > MAX_MODULE
            || limits.fuel == 0
            || limits.fuel > i64::MAX as u64
            || limits.pages == 0
        {
            return Err(Error::Config("invalid reactor size or limits"));
        }
        let pages = Pages::try_from_pages(limits.pages)
            .map_err(|_| Error::Config("page count exceeds wasm32"))?;
        let mut compiler = Cranelift::default();
        compiler.enable_fuel_metering(true);
        compiler.enable_host_interrupts(true);
        let mut engine: Engine = EngineBuilder::new(compiler).into();
        engine.set_tunables(
            BaseTunables::new()
                .with_memory_style(MemoryStyle::Dynamic {
                    offset_guard_size: 0,
                })
                .with_cow_memory(pages),
        );
        let module = Module::new(&engine, source).map_err(|e| Error::Module(e.to_string()))?;
        validate(&module, pages)?;
        let mut exec = instantiate(&engine, &module)?;
        if exec.tables().len() != module.info().tables.len() {
            return Err(Error::Unsupported(
                "every reactor table must be exported once",
            ));
        }
        let memory = exec.memory().clone();
        let exports = &exec.main_instance().exports;
        let init = exports
            .get_typed_function::<(), ()>(exec.store(), "_initialize")
            .map_err(|_| Error::Signature)?;
        let getter = |name| {
            exports
                .get_typed_function::<(), i32>(exec.store(), name)
                .map_err(|_| Error::Signature)
        };
        let boot = getter("boot")?;
        let pointers = [
            getter("text_ptr")?,
            getter("output_ptr")?,
            getter("value_ptr")?,
        ];
        let run = exports
            .get_typed_function::<(i32, i32), i64>(exec.store(), "run")
            .map_err(|_| Error::Signature)?;
        let timer = Watchdog::new(exec.store())?;
        let mut offsets = [0; 3];
        {
            let guard = timer.arm(INIT_TIMEOUT, None)?;
            let store = exec.store_mut();
            store.set_fuel(limits.fuel);
            init.call(store).map_err(guest_error)?;
            if boot.call(store).map_err(guest_error)? != 1 {
                return Err(Error::Transition("reactor initialization failed"));
            }
            for (addr, ptr) in offsets.iter_mut().zip(pointers) {
                *addr = u64::from(ptr.call(store).map_err(guest_error)? as u32);
            }
            if guard.expired() {
                return Err(Error::Timeout);
            }
            let end = memory.view(store).data_size();
            for (i, &p) in offsets.iter().enumerate() {
                if p + MAX_MESSAGE as u64 > end
                    || offsets[..i]
                        .iter()
                        .any(|q| p.abs_diff(*q) < MAX_MESSAGE as u64)
                {
                    return Err(Error::Unsupported("invalid or overlapping reactor buffers"));
                }
            }
        }
        let initial = exec.checkpoint_slot(()).map_err(Error::State)?;
        let template = Arc::new(Template {
            engine,
            module,
            initial,
            offsets,
            fuel: limits.fuel,
        });
        let worker = Lane {
            timer,
            exec,
            memory,
            run,
            owner: Arc::downgrade(&template),
            current: Weak::new(),
        };
        LANE.with(|cell| {
            let mut slot = cell
                .try_borrow_mut()
                .map_err(|_| Error::Transition("reactor lane busy"))?;
            worker.install(&mut slot)
        })?;
        Ok(Self(template))
    }

    /// Start empty. The first message restores the immutable boot image.
    pub fn checkout(&self) -> ReactorSession {
        ReactorSession {
            program: self.clone(),
            thread: thread::current().id(),
            image: Arc::new(Mutex::new(None)),
            closed: false,
        }
    }
}

impl Lane {
    fn new(t: &Arc<Template>) -> Result<Self, Error> {
        let exec = instantiate(&t.engine, &t.module)?;
        let timer = Watchdog::new(exec.store())?;
        let memory = exec.memory().clone();
        let run = exec
            .main_instance()
            .exports
            .get_typed_function::<(i32, i32), i64>(exec.store(), "run")
            .map_err(|_| Error::Signature)?;
        Ok(Self {
            timer,
            exec,
            memory,
            run,
            owner: Arc::downgrade(t),
            current: Weak::new(),
        })
    }

    fn install(self, slot: &mut Option<Self>) -> Result<(), Error> {
        if let Some(old) = slot.as_mut() {
            old.save()?;
        }
        *slot = Some(self);
        Ok(())
    }

    fn save(&mut self) -> Result<(), Error> {
        if let Some(prev) = self.current.upgrade() {
            let saved = self.exec.checkpoint_slot(()).map_err(Error::State)?;
            *prev
                .lock()
                .map_err(|_| Error::Transition("invalid displaced session"))? = Some(saved);
        }
        self.current = Weak::new();
        Ok(())
    }

    fn switch(&mut self, next: &Arc<Image>, initial: &WorldSlot) -> Result<(), Error> {
        if std::ptr::eq(self.current.as_ptr(), Arc::as_ptr(next)) {
            return Ok(());
        }
        self.save()?;
        let mut saved = next
            .lock()
            .map_err(|_| Error::Transition("invalid session"))?;
        self.exec
            .mount_slot(saved.as_ref().unwrap_or(initial))
            .map_err(Error::State)?;
        // The executor now owns the state. Release the suspended image.
        saved.take();
        self.current = Arc::downgrade(next);
        Ok(())
    }

    fn invoke(
        &mut self,
        t: &Template,
        request: &[u8],
        split: usize,
        deadline: Instant,
    ) -> Result<ReactorReply, Error> {
        let [input, output, value] = t.offsets;
        let store = self.exec.store_mut();
        let guard = self.timer.arm(
            deadline.saturating_duration_since(Instant::now()),
            Some(deadline),
        )?;
        self.memory
            .view(store)
            .write(input, request)
            .map_err(|_| Error::Transition("invalid input buffer"))?;
        store.set_fuel(t.fuel);
        let result = self
            .run
            .call(store, request.len() as i32, split as i32)
            .map_err(guest_error)?;
        let read = |addr, len: usize| {
            if len > MAX_MESSAGE {
                return Err(Error::Transition("invalid reactor reply"));
            }
            let mut bytes = vec![0; len];
            if len > 0 {
                self.memory
                    .view(store)
                    .read(addr, &mut bytes)
                    .map_err(|_| Error::Transition("invalid reply buffer"))?;
            }
            Ok(bytes)
        };
        let output = read(output, (result as u64 >> 32) as usize)?;
        let value = read(value, result as u32 as usize)?;
        if guard.expired() {
            return Err(Error::Timeout);
        }
        Ok(ReactorReply { output, value })
    }
}

impl ReactorSession {
    /// Send one bounded request. The split offset divides the two inputs.
    /// A trap, interrupt or malformed reply invalidates only this session.
    pub fn call(
        &mut self,
        request: &[u8],
        split: usize,
        deadline: Instant,
    ) -> Result<ReactorReply, Error> {
        if self.closed {
            return Err(Error::Transition("reactor session closed"));
        }
        if request.len() > MAX_MESSAGE || split > request.len() {
            return Err(Error::Config("invalid reactor request"));
        }
        if deadline <= Instant::now() {
            return Err(Error::Timeout);
        }
        if thread::current().id() != self.thread {
            return Err(Error::Transition("session belongs to another thread"));
        }
        let t = &self.program.0;
        LANE.with(|cell| {
            let mut slot = cell
                .try_borrow_mut()
                .map_err(|_| Error::Transition("reactor lane busy"))?;
            if slot
                .as_ref()
                .is_none_or(|l| !std::ptr::eq(l.owner.as_ptr(), Arc::as_ptr(t)))
            {
                Lane::new(t)?.install(&mut slot)?;
            }
            let lane = slot.as_mut().ok_or(Error::Transition("missing lane"))?;
            lane.switch(&self.image, &t.initial)?;
            let reply = lane.invoke(t, request, split, deadline);
            if reply.is_err() {
                self.closed = true;
                lane.current = Weak::new();
            }
            reply
        })
    }
}

#[cfg(all(test, wasmer_embedded_reactor))]
mod embedded_tests {
    use super::*;

    #[test]
    fn require_exact_source_and_page_limit_before_using_native_code() {
        let pages = Pages::try_from_pages(embedded::MAX_PAGES).unwrap();
        let engine = compiler::engine(pages);
        let guest = embedded::SOURCE;
        assert!(embedded::load(&engine, guest, pages).is_some());
        let mut other = guest.to_vec();
        let last = other.len() - 1;
        other[last] ^= 1;
        assert!(embedded::load(&engine, &other, pages).is_none());
        let other_limit = if pages.pages() == 1 { 2 } else { 1 };
        let pages = Pages::try_from_pages(other_limit).unwrap();
        assert!(embedded::load(&engine, guest, pages).is_none());
    }
}
