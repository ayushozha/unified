//! Syscall imports end inside their own call, as a Linux syscall does.
//!
//! On native, a syscall that waits parks its host thread ([`wlk_host::block_on`]) instead of
//! suspending the guest's stack. A guest the host re-entered through a synchronous call (an
//! embedder's callback, a JavaScript engine calling back into Wasm) cannot suspend, so a wait
//! there blocks rather than traps. What the wait is for runs on other host threads; whatever ends
//! it (a wake, a signal, a kill) unparks this one, and the return to the guest runs the signal's
//! handler or takes the kill.
//!
//! In a browser the same holds on a runtime worker that a `BrowserExecutor` drives: the import
//! parks the worker in `Atomics.wait` ([`wlk_host::can_block`]), and what the syscall waits for
//! completes on other workers. Anywhere else in a browser, where the worker's own event loop may
//! be what completes the wait, a syscall that has to wait suspends the guest (JSPI) as before.
//!
//! While the syscall waits in a ptrace stop, a peer's loader work runs inside the import
//! ([`crate::cooperative::import`]).
//!
//! The imports that switch the guest's stack (`context_create`, `context_switch`) are not made
//! here: their call must suspend.

use wasmer::{AsyncEnv, Function, FunctionEnv, RuntimeError, StoreMut, Value};
use wlk_syscalls::{Control, Syscalls};

use crate::ExecEnv;

/// `shim` as the import of an instance whose environment is `env`.
pub(crate) fn syscall_import<S, Args, Rets>(
    store: &mut StoreMut<'_>,
    env: &FunctionEnv<ExecEnv<S>>,
    shim: impl SyscallImport<S, Args, Rets>,
) -> Function {
    shim.function(store, env)
}

/// An `async` syscall shim of the instance's environment and its Wasm arguments.
pub(crate) trait SyscallImport<S, Args, Rets> {
    fn function(self, store: &mut StoreMut<'_>, env: &FunctionEnv<ExecEnv<S>>) -> Function;
}

macro_rules! syscall_arity {
    ( $( $x:ident ),* ) => {
        // The trait's tuple tells the arities apart; the engine's list for one argument is
        // `( A1 )`, a parenthesized type.
        #[allow(unused_parens)]
        impl<S, F, Rets, $( $x ),*> SyscallImport<S, ( $( $x, )* ), Rets> for F
        where
            S: Syscalls + Control + Send + Sync + 'static,
            F: for<'e> AsyncFn(&'e mut AsyncEnv<ExecEnv<S>>, $( $x ),*) -> Result<Rets, RuntimeError>
                + 'static,
            Rets: wasmer::WasmTypeList + 'static,
            ( $( $x ),* ): wasmer::WasmTypeList + 'static,
            $( $x: wasmer::FromToNativeWasmType + 'static, )*
        {
            #[allow(non_snake_case)]
            fn function(
                self,
                store: &mut StoreMut<'_>,
                env: &FunctionEnv<ExecEnv<S>>,
            ) -> Function {
                let shim = std::rc::Rc::new(self);
                Function::new_typed_async(
                    store,
                    env,
                    move |cx: &mut AsyncEnv<ExecEnv<S>>, $( $x: $x ),*| {
                        if wlk_host::can_block() {
                            let outer = cx.clone();
                            return wasmer::Deferred::ready(wlk_host::block_on(
                                crate::cooperative::import(outer, shim(cx, $( $x ),*)),
                            ));
                        }
                        let (shim, mut cx) = (shim.clone(), cx.clone());
                        wasmer::Deferred::pending(async move { shim(&mut cx, $( $x ),*).await })
                    },
                )
            }
        }
    };
}

syscall_arity!();
syscall_arity!(A1);
syscall_arity!(A1, A2);
syscall_arity!(A1, A2, A3);
syscall_arity!(A1, A2, A3, A4);
syscall_arity!(A1, A2, A3, A4, A5);
syscall_arity!(A1, A2, A3, A4, A5, A6);
syscall_arity!(A1, A2, A3, A4, A5, A6, A7);
syscall_arity!(A1, A2, A3, A4, A5, A6, A7, A8);
syscall_arity!(A1, A2, A3, A4, A5, A6, A7, A8, A9);

/// [`syscall_import`] for a shim of [`Value`]s, of type `ty`.
pub(crate) fn dynamic_syscall_import<S, F>(
    store: &mut StoreMut<'_>,
    env: &FunctionEnv<ExecEnv<S>>,
    ty: wasmer::FunctionType,
    shim: F,
) -> Function
where
    S: Syscalls + Control + Send + Sync + 'static,
    F: for<'e> AsyncFn(
            &'e mut AsyncEnv<ExecEnv<S>>,
            &'e [Value],
        ) -> Result<Vec<Value>, RuntimeError>
        + 'static,
{
    let shim = std::rc::Rc::new(shim);
    Function::new_async(
        store,
        env,
        ty,
        move |cx: &mut AsyncEnv<ExecEnv<S>>, args: &[Value]| {
            if wlk_host::can_block() {
                let outer = cx.clone();
                return wasmer::Deferred::ready(wlk_host::block_on(crate::cooperative::import(
                    outer,
                    shim(cx, args),
                )));
            }
            let (shim, mut cx, args) = (shim.clone(), cx.clone(), args.to_vec());
            wasmer::Deferred::pending(async move { shim(&mut cx, &args).await })
        },
    )
}
