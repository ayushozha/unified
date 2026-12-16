//! Exits and identity: `proc_exit`, `proc_exit2`, `thread_exit`, `proc_id`, `thread_id`,
//! `sched_yield`.

use wasmer::RuntimeError;
use wlk_syscalls::{Control, Syscalls};

use crate::shim::{self, Env};

/// `exit_group`. v1's exit code is a `u32`; Linux keeps its low 8 bits.
pub(crate) async fn proc_exit<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    code: i32,
) -> Result<(), RuntimeError> {
    shim::void(&env, "proc_exit", async |frame| {
        frame.syscalls.exit_group(&frame.caller(), code).await?;
        Ok(())
    })
    .await
}

/// v1 ignores the supplied status and ends the process when its leader exits.
pub(crate) async fn thread_exit<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    _code: i32,
) -> Result<(), RuntimeError> {
    shim::void(&env, "thread_exit", async |frame| {
        let caller = frame.caller();
        if frame.task == frame.process() {
            frame.syscalls.exit_group(&caller, 0).await?;
        } else {
            frame.syscalls.exit(&caller, 0).await?;
        }
        Ok(())
    })
    .await
}

pub(crate) async fn proc_id<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    out: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        let pid = frame.syscalls.getpid(&frame.caller()).await?;
        frame.write(out as u32, &(pid as u32)).await
    })
    .await
}

pub(crate) async fn thread_id<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    out: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        let tid = frame.syscalls.gettid(&frame.caller()).await?;
        frame.write(out as u32, &(tid as u32)).await
    })
    .await
}

pub(crate) async fn sched_yield<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        frame.syscalls.sched_yield(&frame.caller()).await?;
        Ok(())
    })
    .await
}
