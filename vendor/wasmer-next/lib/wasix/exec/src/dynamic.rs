//! Store-local authority borrowed by the four generated dynamic-loader shims.
use crate::ImportEnv;
use wlk_abi::{Cstr, DlFlags, DlHandle, DlHandlePtr, Uptr, UptrPtr};
use wlk_syscalls::{Caller, DynamicLinker, Errno, LocalFuture, SysResult, UserSliceMut};

/// An import-local adapter. Neither the kernel nor its futures retain this borrowed object.
pub struct GuestDynamicLinker<'a, S: Send + Sync + 'static> {
    env: &'a ImportEnv<'a, S>,
    unwind: Option<&'a crate::GuestUnwind>,
}
impl<'a, S: Send + Sync + 'static> GuestDynamicLinker<'a, S> {
    pub fn new(env: &'a ImportEnv<'a, S>) -> Self {
        Self { env, unwind: None }
    }
    pub fn new_with_unwind(env: &'a ImportEnv<'a, S>, unwind: &'a crate::GuestUnwind) -> Self {
        Self {
            env,
            unwind: Some(unwind),
        }
    }
}
impl<S: Send + Sync + 'static> GuestDynamicLinker<'_, S> {
    fn abi(&self) -> SysResult<std::sync::Arc<dyn crate::AbiInstance<S>>> {
        let abi = self.env.with(|env| env.data().abi().cloned());
        Ok(abi.ok_or(Errno::ENOSYS)?)
    }
}
impl<S: Send + Sync + 'static> DynamicLinker for GuestDynamicLinker<'_, S> {
    #[allow(clippy::too_many_arguments)]
    fn dl_open<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        file: Cstr,
        flags: DlFlags,
        search_path: Cstr,
        caller_addr: Uptr,
        handle: DlHandlePtr,
        err: UserSliceMut,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async move {
            // Snapshot the ABI: its work reaches the store in slices of its own.
            let abi = self.abi()?;
            match self.unwind {
                Some(unwind) => {
                    abi.dl_open_with_unwind(
                        self.env,
                        caller,
                        file,
                        flags,
                        search_path,
                        caller_addr,
                        handle,
                        err,
                        unwind,
                    )
                    .await
                }
                None => {
                    abi.dl_open(
                        self.env,
                        caller,
                        file,
                        flags,
                        search_path,
                        caller_addr,
                        handle,
                        err,
                    )
                    .await
                }
            }
        })
    }

    fn dl_sym<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        handle: DlHandle,
        symbol: Cstr,
        caller_addr: Uptr,
        addr: UptrPtr,
        err: UserSliceMut,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async move {
            // Snapshot the ABI: its work reaches the store in slices of its own.
            let abi = self.abi()?;
            abi.dl_sym(self.env, caller, handle, symbol, caller_addr, addr, err)
                .await
        })
    }

    fn dl_close<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        handle: DlHandle,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async move {
            // Snapshot the ABI: its work reaches the store in slices of its own.
            let abi = self.abi()?;
            abi.dl_close(self.env, caller, handle).await
        })
    }

    fn dl_next_init<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        ctors: UptrPtr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async move {
            // Snapshot the ABI: its work reaches the store in slices of its own.
            let abi = self.abi()?;
            abi.dl_next_init(self.env, caller, ctors).await
        })
    }
}

#[cfg(all(test, feature = "sys"))]
mod tests {
    use super::*;
    use crate::{AbiInstance, Entry, EntryReturn, ExecEnv, Sigreturn, VforkResume};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex, atomic::Ordering};
    use wasmer::{AsyncEnv, Function, FunctionEnv, Instance, Module, RuntimeError, Store};
    use wlk_syscalls::{GuestAction, SignalFrame, TaskId};

    /// What a look at the loader's work after a `take_pending` finds.
    enum Late {
        /// A round that parked the task while this signal was queued for it.
        Round(SignalFrame),
        /// A round that failed, as a fatal signal ends a parked participant's wait.
        Fails,
    }
    #[derive(Default)]
    struct Probe {
        /// The `take_pending` calls made before each look at the loader's work.
        looks: Mutex<Vec<u32>>,
        /// Taken in order, one by each look after a `take_pending`.
        late: Mutex<VecDeque<Late>>,
        delivered: Mutex<Vec<i32>>,
    }
    impl AbiInstance<crate::process::tests::Recorder> for Probe {
        fn loader_work<'a>(
            &'a self,
            env: &'a ImportEnv<'_, crate::process::tests::Recorder>,
        ) -> LocalFuture<'a, Result<bool, RuntimeError>> {
            Box::pin(async move {
                let control = env.with(|env| env.data().syscalls().clone());
                let taken = control.pending_calls.load(Ordering::SeqCst);
                self.looks.lock().unwrap().push(taken);
                let late = match taken {
                    0 => None,
                    _ => self.late.lock().unwrap().pop_front(),
                };
                match late {
                    None => Ok(false),
                    Some(Late::Round(frame)) => {
                        control.queue(TaskId(1), GuestAction::Signal(frame));
                        Ok(true)
                    }
                    Some(Late::Fails) => Err(RuntimeError::new("loader round failed")),
                }
            })
        }
        fn dl_close<'a>(
            &'a self,
            env: &'a ImportEnv<'_, crate::process::tests::Recorder>,
            caller: &'a Caller<'_>,
            handle: DlHandle,
        ) -> LocalFuture<'a, SysResult<i32>> {
            Box::pin(async move {
                assert_eq!(caller.task(), TaskId(1));
                assert_eq!(handle.0, 9);
                // The adapter holds no slice across the ABI's work: this one would panic.
                env.with(|_| ());
                Ok(77)
            })
        }
        fn start<'a>(
            &'a self,
            _: &'a Entry<'a, crate::process::tests::Recorder>,
        ) -> LocalFuture<'a, Result<(), RuntimeError>> {
            unreachable!()
        }
        fn on_entry_return(&self) -> EntryReturn {
            EntryReturn::Fault
        }
        fn start_thread<'a>(
            &'a self,
            _: &'a Entry<'a, crate::process::tests::Recorder>,
            _: i32,
            _: wlk_syscalls::ThreadStart,
        ) -> LocalFuture<'a, Result<(), RuntimeError>> {
            unreachable!()
        }
        fn on_thread_return(&self) -> EntryReturn {
            EntryReturn::Fault
        }
        fn deliver_signal<'a>(
            &'a self,
            _: &'a ImportEnv<'_, crate::process::tests::Recorder>,
            frame: &'a SignalFrame,
            restart: bool,
        ) -> LocalFuture<'a, Result<Sigreturn, RuntimeError>> {
            self.delivered.lock().unwrap().push(frame.info.si_signo);
            Box::pin(async move {
                Ok(Sigreturn {
                    mask: None,
                    restart,
                })
            })
        }
        fn vfork_resume<'a>(
            &'a self,
            _: &'a ImportEnv<'_, crate::process::tests::Recorder>,
            _: TaskId,
            _: i32,
        ) -> LocalFuture<'a, VforkResume> {
            unreachable!()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    async fn invoke(cx: &mut AsyncEnv<ExecEnv<crate::process::tests::Recorder>>) -> i32 {
        let env = ImportEnv::new(cx);
        let memory = crate::GuestMemory::new(&env);
        let caller = Caller::new(TaskId(1), &memory);
        GuestDynamicLinker::new(&env)
            .dl_close(&caller, DlHandle(9))
            .await
            .unwrap()
    }
    const UNWOUND: i32 = -2;
    async fn complete(cx: &mut AsyncEnv<ExecEnv<crate::process::tests::Recorder>>) -> i32 {
        let env = ImportEnv::new(cx);
        let control = env.with(|env| env.data().syscalls().clone());
        match crate::complete(&env, &*control, TaskId(1), Ok(77)).await {
            crate::Outcome::Return(Ok(value)) => value,
            crate::Outcome::Unwind(_) => UNWOUND,
            _ => -1,
        }
    }
    #[test]
    fn borrowed_loader_releases_environment_guard_before_abi_work() {
        let (mut store, env, _, _) = setup();
        let function = Function::new_typed_async(&mut store, &env, invoke);
        assert_eq!(call(store, function), 77);
    }
    /// `take_pending` clears the notification a loader round sent its participants, so a
    /// round that began after the last look at the loader would never be served.
    #[test]
    fn return_to_guest_looks_at_loader_work_after_the_last_take_pending() {
        let (mut store, env, probe, control) = setup();
        let function = Function::new_typed_async(&mut store, &env, complete);
        assert_eq!(call(store, function), 77);
        let taken = control.pending_calls.load(Ordering::SeqCst);
        assert!(taken > 0);
        assert_eq!(probe.looks.lock().unwrap().last(), Some(&taken));
    }
    /// A loader round served after the last `take_pending` may park the task while a signal
    /// is queued for it; the signal is delivered before the guest resumes, not at its next
    /// syscall, and the last look at the loader still follows the last `take_pending`.
    #[test]
    fn return_to_guest_delivers_a_signal_queued_during_a_late_loader_round() {
        let (mut store, env, probe, control) = setup();
        probe
            .late
            .lock()
            .unwrap()
            .push_back(Late::Round(frame(wlk_abi::Signal::SIGUSR1)));
        let function = Function::new_typed_async(&mut store, &env, complete);
        assert_eq!(call(store, function), 77);
        assert_eq!(
            *probe.delivered.lock().unwrap(),
            [wlk_abi::Signal::SIGUSR1.0]
        );
        let taken = control.pending_calls.load(Ordering::SeqCst);
        assert_eq!(probe.looks.lock().unwrap().last(), Some(&taken));
    }
    /// Rounds that keep coming hold the task in `complete` only while they do: each signal
    /// queued during one is delivered, and the guest resumes once a look finds no round.
    #[test]
    fn return_to_guest_serves_late_loader_rounds_until_none_is_left() {
        let (mut store, env, probe, control) = setup();
        let signals = [
            wlk_abi::Signal::SIGUSR1,
            wlk_abi::Signal::SIGUSR2,
            wlk_abi::Signal::SIGALRM,
        ];
        probe
            .late
            .lock()
            .unwrap()
            .extend(signals.map(|signal| Late::Round(frame(signal))));
        let function = Function::new_typed_async(&mut store, &env, complete);
        assert_eq!(call(store, function), 77);
        assert_eq!(
            *probe.delivered.lock().unwrap(),
            signals.map(|signal| signal.0)
        );
        let taken = control.pending_calls.load(Ordering::SeqCst);
        assert_eq!(probe.looks.lock().unwrap().last(), Some(&taken));
    }
    /// A failed look after the last `take_pending` unwinds the call, as the first look does.
    #[test]
    fn return_to_guest_unwinds_when_the_last_loader_look_fails() {
        let (mut store, env, probe, _) = setup();
        probe.late.lock().unwrap().push_back(Late::Fails);
        let function = Function::new_typed_async(&mut store, &env, complete);
        assert_eq!(call(store, function), UNWOUND);
        assert!(probe.delivered.lock().unwrap().is_empty());
    }
    fn frame(signal: wlk_abi::Signal) -> SignalFrame {
        SignalFrame {
            trampoline: 0,
            info: wlk_abi::Siginfo {
                si_signo: signal.0,
                si_errno: 0,
                si_code: 0,
                sifields: [0; 116],
            },
            handler: 1,
            flags: 0,
            mask: 0,
            altstack: (0, 0, 0),
        }
    }
    #[allow(clippy::type_complexity)]
    fn setup() -> (
        Store,
        FunctionEnv<ExecEnv<crate::process::tests::Recorder>>,
        Arc<Probe>,
        Arc<crate::process::tests::Recorder>,
    ) {
        use crate::process::tests::{NoThreads, Recorder};
        let mut store = Store::default();
        let control = Arc::new(Recorder::default());
        let host = Arc::new(NoThreads);
        let spawner = crate::process::spawner(
            store.engine().clone(),
            control.clone(),
            host.clone(),
            Arc::new(crate::Abis::wasixv2()),
        );
        let env = FunctionEnv::new(
            &mut store,
            ExecEnv::new(
                control.clone(),
                TaskId(1),
                crate::process::ProcExports::new(spawner, Arc::default()),
                host,
            ),
        );
        let probe = Arc::new(Probe::default());
        env.as_mut(&mut store).set_binding(probe.clone());
        (store, env, probe, control)
    }
    fn call(mut store: Store, function: Function) -> i32 {
        let module = Module::new(&store, wat::parse_str("(module (import \"test\" \"invoke\" (func $f (result i32))) (func (export \"run\") (result i32) call $f))").unwrap()).unwrap();
        let instance = Instance::new(
            &mut store,
            &module,
            &wasmer::imports! { "test" => { "invoke" => function } },
        )
        .unwrap();
        let run = instance.exports.get_function("run").unwrap();
        let values = futures::executor::block_on(run.call_async(&mut store, &[])).unwrap();
        values[0].i32().unwrap()
    }
}
