//! Force kill: how a task the kernel killed leaves guest code that makes no syscalls.
//!
//! The kernel marks a task's [`WorkFlag`] killed when its death is certain and kicks it, with no
//! kernel lock held (`signal_wake_up(t, fatal)` and `kick_process`). Here the kick interrupts the
//! engine store the task runs on, but only while the store runs the task's guest code
//! ([`Guest::state`]): an interrupt cancels the host futures the store has suspended, which a
//! task inside a syscall would lose mid-flight. A task inside a syscall needs no kick; the
//! kernel wakes its wait, and its return to the guest ([`ExecEnv::resume_guest`]) takes the
//! kill.
//!
//! The guest state and the killed bit are a Dekker pair, both `SeqCst`. The guest side marks
//! guest code running and then reads `killed`: before every guest entry
//! ([`ExecEnv::enter_guest`]), on every return to the guest from a syscall, and as an import
//! throws an exception the guest may catch ([`ExecEnv::unwind_to_guest`]: a handler's
//! `siglongjmp`, a vfork return). The kernel side sets `killed` and then reads the state. At
//! least one side sees the other: either the guest does not go on, or the kick interrupts it.
//! A kick marks the state [`KICKED`] as it interrupts, so host code that finds the task killed
//! knows whether the store is interrupted: then it leaves the store at once rather than wait on
//! it ([`Resume::Interrupted`], [`Entry::end`]).
//!
//! The kick interrupts the store only while it runs the task it was made for. A vfork child
//! runs on its parent's stack, which an interrupt would end too, though the parent lives on: the
//! child's guest code is [`FOREIGN`], which no kick interrupts, a late one of the parent's
//! included. The child's kill waits for its next syscall, and a kill of the parent, which leaves
//! the child running, for the child to hand the store back ([`ExecEnv::switch`]).
//!
//! One window is left. The engine drops an interrupt of a store with no guest call installed
//! (`StoreNotRunning`), and a top-level call marks guest code running before the engine
//! installs it. A kick in between is lost, so the CPU sampler kicks a killed task's flag again
//! on every tick while the task runs guest code ([`crate::cputime`]). A host without a thread
//! CPU clock (all but Linux and Android) samples at syscall boundaries, has no ticks, and so no
//! retry.
//!
//! [`ExecEnv::resume_guest`]: crate::ExecEnv
//! [`ExecEnv::enter_guest`]: crate::ExecEnv
//! [`ExecEnv::unwind_to_guest`]: crate::ExecEnv
//! [`ExecEnv::switch`]: crate::ExecEnv

use std::sync::{
    Arc, Weak,
    atomic::{AtomicU8, Ordering},
};

use wasmer::{AsStoreMut, RuntimeError};
use wlk_syscalls::{Kick, TaskId, WorkFlag};

/// What interrupts the guest code of one store.
#[cfg(all(unix, feature = "sys", not(target_family = "wasm")))]
pub(crate) type Interrupter = wasmer::Interrupter;

/// No engine interrupt: a kill waits for the guest's next syscall.
#[cfg(not(all(unix, feature = "sys", not(target_family = "wasm"))))]
#[derive(Clone)]
pub(crate) struct Interrupter(std::convert::Infallible);

#[cfg(not(all(unix, feature = "sys", not(target_family = "wasm"))))]
impl Interrupter {
    fn interrupt(&self) {
        match self.0 {}
    }
}

/// The interrupter of `store`, when its engine can interrupt running guest code.
pub(crate) fn interrupter(store: &mut impl AsStoreMut) -> Option<Interrupter> {
    #[cfg(all(unix, feature = "sys", not(target_family = "wasm")))]
    if store.as_store_ref().engine().is_sys() {
        return Some(store.objects_mut().interrupter());
    }
    let _ = store;
    None
}

/// What the store runs, as [`Guest::state`] tells it.
const IDLE: u8 = 0;
/// Guest code of the task the store was made for: a kick interrupts it.
const RUNNING: u8 = 1;
/// [`RUNNING`], and a kick interrupted the store: the interrupt stays set until the store's
/// outermost guest call ends, so host code must not wait on the store any more.
const KICKED: u8 = 2;
/// Guest code of a vfork child on the owner's stack, which no kick interrupts.
const FOREIGN: u8 = 3;

/// The guest code of one store, as the kick of the task that runs on it sees it.
#[derive(Default)]
pub(crate) struct Guest {
    /// What the store runs: guest code ([`RUNNING`], [`KICKED`], [`FOREIGN`]) from a guest
    /// entry or a return to the guest after a syscall, host code ([`IDLE`]) from a syscall's
    /// start.
    state: AtomicU8,
    interrupter: Option<Interrupter>,
    /// The task the store was made for, the only one whose stack is all of the store's.
    owner: Option<TaskId>,
}

/// How the guest goes on after a syscall ([`Guest::resume`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Resume {
    /// It runs its code.
    Guest,
    /// The task is killed, and no kick can interrupt the store: its work can run again.
    Work,
    /// The task is killed, and a kick interrupted the store: the import must leave it.
    Interrupted,
}

impl Guest {
    pub(crate) fn new(interrupter: Option<Interrupter>, owner: TaskId) -> Self {
        Self {
            state: AtomicU8::new(IDLE),
            interrupter,
            owner: Some(owner),
        }
    }

    /// Whether the store was made for `task`, rather than running it as a vfork child on its
    /// parent's stack.
    pub(crate) fn owns(&self, task: TaskId) -> bool {
        self.owner == Some(task)
    }

    /// Whether a kill of `task` may interrupt this guest: the store runs it as its own task and
    /// can be interrupted.
    pub(crate) fn interruptible(&self, task: TaskId) -> bool {
        self.interrupter.is_some() && self.owner == Some(task)
    }

    /// The state of guest code that `task` runs.
    fn running(&self, task: TaskId) -> u8 {
        if self.owner == Some(task) {
            RUNNING
        } else {
            FOREIGN
        }
    }

    /// A syscall starts: the store runs host code for the task from now on. A kick that saw
    /// the guest run just before still interrupts the store, which ends the syscall; the task is
    /// dying, and the state stays [`KICKED`] so that its return to the guest knows.
    #[inline]
    pub(crate) fn leave(&self) {
        let _ = self
            .state
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |state| {
                (state != KICKED).then_some(IDLE)
            });
    }

    /// The guest of `task` resumes after a syscall, unless `work` is killed.
    pub(crate) fn resume(&self, task: TaskId, work: &WorkFlag) -> Resume {
        let running = self.running(task);
        let marked = self
            .state
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |state| {
                (state != KICKED).then_some(running)
            });
        if marked.is_err() {
            // A kick interrupted the store as the syscall started: only a killed task is kicked.
            return Resume::Interrupted;
        }
        if !work.killed() {
            return Resume::Guest;
        }
        match self
            .state
            .compare_exchange(running, IDLE, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => Resume::Work,
            Err(_) => Resume::Interrupted,
        }
    }

    /// The guest of `task` is entered, unless `work` is killed; the entry ends with
    /// [`Entry::end`]. A vfork child enters even when killed: an interrupt would end its parent's
    /// stack, so its kill waits for its next syscall.
    pub(crate) fn enter(
        self: &Arc<Self>,
        task: TaskId,
        work: &WorkFlag,
    ) -> Result<Entry, RuntimeError> {
        let running = self.running(task);
        let previous = self.state.swap(running, Ordering::SeqCst);
        let entry = Entry {
            guest: Some(self.clone()),
            previous,
        };
        if running == RUNNING && work.killed() {
            entry.end();
            return Err(interrupted());
        }
        Ok(entry)
    }

    fn kick(&self) {
        let mut state = self.state.load(Ordering::SeqCst);
        let kicked = loop {
            if !matches!(state, RUNNING | KICKED) {
                break false;
            }
            match self.state.compare_exchange_weak(
                state,
                KICKED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break true,
                Err(now) => state = now,
            }
        };
        if kicked && let Some(interrupter) = &self.interrupter {
            interrupter.interrupt();
        }
    }
}

/// A guest entry ([`Guest::enter`]); the store runs what it ran before once it ends.
pub(crate) struct Entry {
    guest: Option<Arc<Guest>>,
    previous: u8,
}

impl Entry {
    /// Ends the entry. `true` when a kick interrupted the store meanwhile: the interrupt stays
    /// set while an outer guest call runs, so the caller must leave the store.
    pub(crate) fn end(mut self) -> bool {
        self.restore()
    }

    fn restore(&mut self) -> bool {
        let Some(guest) = self.guest.take() else {
            return false;
        };
        let kicked = guest.state.swap(self.previous, Ordering::SeqCst) == KICKED;
        if kicked && self.previous == RUNNING {
            // The outer guest code was interrupted with it.
            guest.state.store(KICKED, Ordering::SeqCst);
        }
        kicked
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.restore();
    }
}

/// The error a killed task's guest call ends with: the trap of an engine interrupt, which
/// [`crate::ended`] makes the end of the task by its pending fatal signal. The guest cannot
/// catch it.
pub(crate) fn interrupted() -> RuntimeError {
    #[cfg(feature = "sys")]
    {
        wasmer::sys::vm::Trap::lib(wasmer_types::TrapCode::HostInterrupt).into()
    }
    #[cfg(not(feature = "sys"))]
    {
        RuntimeError::user(Box::new(Killed))
    }
}

/// [`interrupted`] on an engine without the interrupt's trap.
#[cfg(not(feature = "sys"))]
#[derive(Debug, thiserror::Error)]
#[error("the task was killed")]
struct Killed;

/// Whether `error` ended a guest call because its task was killed: an engine interrupt, or
/// [`interrupted`].
pub(crate) fn is_interrupted(error: &RuntimeError) -> bool {
    #[cfg(not(feature = "sys"))]
    if error.downcast_ref::<Killed>().is_some() {
        return true;
    }
    error.clone().to_trap() == Some(wasmer_types::TrapCode::HostInterrupt)
}

/// The kick of one task's work flag, bound to the guest of the store the task runs on. Dropping
/// it unbinds the kick, unless the flag was bound anew since.
pub(crate) struct Binding {
    work: Arc<WorkFlag>,
    kick: Kick,
}

impl Binding {
    pub(crate) fn new(guest: &Arc<Guest>, work: &Arc<WorkFlag>) -> Self {
        let guest: Weak<Guest> = Arc::downgrade(guest);
        let kick: Kick = Arc::new(move || {
            if let Some(guest) = guest.upgrade() {
                guest.kick();
            }
        });
        work.set_kick(Some(kick.clone()));
        Self {
            work: work.clone(),
            kick,
        }
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.work.unset_kick(&self.kick);
    }
}

#[cfg(all(test, unix, feature = "sys", not(target_family = "wasm")))]
mod tests {
    use std::sync::atomic::AtomicBool;

    use wasmer::{Instance, Module, Store, imports};

    use super::*;

    const OWNER: TaskId = TaskId(1);
    const CHILD: TaskId = TaskId(2);

    const COUNT: &str = r#"(module
        (func (export "count") (param i32)
            (loop $l
                (local.set 0 (i32.sub (local.get 0) (i32.const 1)))
                (br_if $l (local.get 0)))))"#;

    fn count(store: &mut Store) -> wasmer::Function {
        let module = Module::new(store, wat::parse_str(COUNT).unwrap()).unwrap();
        let instance = Instance::new(store, &module, &imports! {}).unwrap();
        instance.exports.get_function("count").unwrap().clone()
    }

    /// A store whose modules poll for the engine's interrupt.
    fn store() -> Store {
        use wasmer::sys::{CompilerConfig as _, Cranelift, EngineBuilder};
        let mut config = Cranelift::default();
        config.enable_host_interrupts(true);
        Store::new(wasmer::Engine::from(EngineBuilder::new(config).engine()))
    }

    fn state(guest: &Guest) -> u8 {
        guest.state.load(Ordering::SeqCst)
    }

    /// The window the CPU sampler's retry closes: the engine drops an interrupt of a store
    /// with no guest call installed, so a kick between a top-level entry's killed check and the
    /// engine's install of the call does not stop the call.
    #[test]
    fn a_kick_before_the_engine_installs_the_call_is_lost() {
        let mut store = store();
        let count = count(&mut store);
        let guest = Arc::new(Guest::new(interrupter(&mut store), OWNER));
        let work = Arc::new(WorkFlag::default());
        let _binding = Binding::new(&guest, &work);

        let entry = guest.enter(OWNER, &work).expect("not killed yet");
        // The kill lands after the check, before the call.
        work.kill(9);
        work.kick();
        let result = count.call(&mut store, &[wasmer::Value::I32(1000)]);
        assert!(entry.end(), "the kick fired");
        assert!(
            result.is_ok(),
            "the kick found no installed call: {result:?}"
        );
        assert!(
            guest.enter(OWNER, &work).is_err(),
            "the next entry sees the kill"
        );
    }

    /// Kicks retried while the task is killed and its guest runs, as the CPU sampler does, end
    /// a guest that spins without a syscall, with the trap of an engine interrupt.
    #[test]
    fn a_retried_kick_ends_a_spinning_guest() {
        let mut store = store();
        let spin = wat::parse_str(r#"(module (func (export "spin") (loop br 0)))"#).unwrap();
        let module = Module::new(&store, spin).unwrap();
        let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
        let spin = instance.exports.get_function("spin").unwrap().clone();
        let guest = Arc::new(Guest::new(interrupter(&mut store), OWNER));
        assert!(guest.interruptible(OWNER));
        assert!(
            !guest.interruptible(CHILD),
            "a vfork child of the task is not"
        );
        let work = Arc::new(WorkFlag::default());
        let _binding = Binding::new(&guest, &work);

        let entry = guest.enter(OWNER, &work).expect("not killed yet");
        // The kill, and the sampler's retry, on another thread until the call ends.
        let done = Arc::new(AtomicBool::new(false));
        let sampler = std::thread::spawn({
            let (work, done) = (work.clone(), done.clone());
            move || {
                work.kill(9);
                while !done.load(Ordering::SeqCst) {
                    work.kick();
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });
        let result = spin.call(&mut store, &[]);
        assert!(entry.end(), "the kick fired");
        done.store(true, Ordering::SeqCst);
        sampler.join().unwrap();
        let error = result.expect_err("the spin ends with a trap");
        assert_eq!(error.to_trap(), Some(wasmer_types::TrapCode::HostInterrupt));
        assert_eq!(state(&guest), IDLE, "the entry ended");
    }

    /// A killed task does not resume its guest after a syscall: with no kick in between its
    /// work runs again; after a kick it leaves the store. A binding replaced by the task's next
    /// store is not unbound by the old one.
    #[test]
    fn a_killed_task_does_not_resume_and_rebinding_keeps_the_new_kick() {
        let guest = Arc::new(Guest::new(None, OWNER));
        let work = Arc::new(WorkFlag::default());
        assert_eq!(guest.resume(OWNER, &work), Resume::Guest);
        guest.leave();
        work.kill(9);
        assert_eq!(guest.resume(OWNER, &work), Resume::Work);
        assert_eq!(state(&guest), IDLE);

        let first = Binding::new(&guest, &work);
        let second = Binding::new(&guest, &work);
        drop(first);
        let bound = work.set_kick(None);
        assert!(bound.is_some_and(|kick| Arc::ptr_eq(&kick, &second.kick)));
    }

    /// A kick that interrupted the store just before a syscall started is not forgotten: the
    /// syscall's return to the guest leaves the store rather than run the task's work in it.
    #[test]
    fn a_kick_just_before_a_syscall_leaves_the_store_at_its_return() {
        let guest = Arc::new(Guest::new(None, OWNER));
        let work = Arc::new(WorkFlag::default());
        let _binding = Binding::new(&guest, &work);
        let entry = guest.enter(OWNER, &work).unwrap();
        work.kill(9);
        work.kick();
        guest.leave();
        assert_eq!(
            state(&guest),
            KICKED,
            "the syscall runs in an interrupted store"
        );
        assert_eq!(guest.resume(OWNER, &work), Resume::Interrupted);
        assert!(entry.end(), "the entry's caller leaves the store too");
    }

    /// A kick during a nested guest call, such as a signal handler, reaches the import that
    /// made the call, which must leave the store.
    #[test]
    fn a_kick_during_a_nested_call_reaches_the_import_that_made_it() {
        let guest = Arc::new(Guest::new(None, OWNER));
        let work = Arc::new(WorkFlag::default());
        let _binding = Binding::new(&guest, &work);
        let outer = guest.enter(OWNER, &work).unwrap();
        guest.leave();
        let nested = guest.enter(OWNER, &work).unwrap();
        work.kill(9);
        work.kick();
        assert!(
            nested.end(),
            "the import that made the call leaves the store"
        );
        assert_eq!(state(&guest), IDLE, "back in the import");
        assert!(!outer.end(), "the kick hit the nested call only");
    }

    /// A vfork child runs on its parent's stack: no kick interrupts it, a stale one of the
    /// parent included, and it enters its guest even when killed.
    #[test]
    fn no_kick_interrupts_a_vfork_child() {
        let guest = Arc::new(Guest::new(None, OWNER));
        let parent = Arc::new(WorkFlag::default());
        let child = Arc::new(WorkFlag::default());
        let binding = Binding::new(&guest, &parent);
        // The kernel took the kick before the switch to the child unbound it.
        let stale = parent.set_kick(None).unwrap();
        drop(binding);
        assert_eq!(guest.resume(CHILD, &child), Resume::Guest);
        parent.kill(9);
        stale();
        assert_eq!(
            state(&guest),
            FOREIGN,
            "the stale kick of the parent did nothing"
        );
        child.kill(9);
        assert_eq!(guest.resume(CHILD, &child), Resume::Work);
        let entry = guest
            .enter(CHILD, &child)
            .expect("a killed vfork child still enters");
        assert!(!entry.end());
    }
}
