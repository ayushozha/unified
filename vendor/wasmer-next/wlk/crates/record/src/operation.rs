//! Register-level operation identifiers and exact syscall outcomes.
use super::Error;
use bincode::{Decode, Encode};
use wlk_syscalls::{SysErr, SysResult, Syscall, SyscallRet};

/// WASIX extensions have no Linux number. Three carry an extra argument
/// beyond [`Syscall::args`]. The declaration order is part of the v1 encoding.
#[derive(Encode, Decode, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Operation {
    Linux(u32),
    StartupSize,
    StartupGet,
    ThreadSpawn,
    SignalCallbackRegister,
    CallDynamic,
    ReflectSignature(u32),
    ClosureAllocate,
    ClosurePrepare(u32),
    ClosureFree,
    StackSave,
    StackRestore,
    ContextCreate,
    ContextSwitch,
    ContextDestroy,
    DlOpen(u32),
    DlSym,
    DlClose,
    DlNextInit,
}

impl Operation {
    pub(super) fn of(call: Syscall) -> Result<Self, Error> {
        use Syscall::*;
        Ok(match call {
            StartupSize => Self::StartupSize,
            StartupGet { .. } => Self::StartupGet,
            ThreadSpawn { .. } => Self::ThreadSpawn,
            SignalCallbackRegister { .. } => Self::SignalCallbackRegister,
            CallDynamic { .. } => Self::CallDynamic,
            ReflectSignature { result_size, .. } => Self::ReflectSignature(result_size),
            ClosureAllocate { .. } => Self::ClosureAllocate,
            ClosurePrepare { env_, .. } => Self::ClosurePrepare(env_),
            ClosureFree { .. } => Self::ClosureFree,
            StackSave { .. } => Self::StackSave,
            StackRestore { .. } => Self::StackRestore,
            ContextCreate { .. } => Self::ContextCreate,
            ContextSwitch { .. } => Self::ContextSwitch,
            ContextDestroy { .. } => Self::ContextDestroy,
            DlOpen { err, .. } => Self::DlOpen(err.len),
            DlSym { .. } => Self::DlSym,
            DlClose { .. } => Self::DlClose,
            DlNextInit { .. } => Self::DlNextInit,
            _ => Self::Linux(call.nr().ok_or(Error::Unsupported)?),
        })
    }
}

#[derive(Encode, Decode, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    Value(i64),
    Errno(i32),
    NamespaceBoundary,
    NamespaceMutation,
    GuestUnwind,
    Restart,
    RestartNoIntr,
    RestartNoHand,
    RestartBlock,
    Cancelled,
}

impl From<SysResult<SyscallRet>> for Outcome {
    fn from(result: SysResult<SyscallRet>) -> Self {
        match result {
            Ok(ret) => Self::Value(ret.to_raw()),
            Err(SysErr::Errno(errno)) => Self::Errno(errno.0),
            Err(SysErr::NamespaceBoundary) => Self::NamespaceBoundary,
            Err(SysErr::NamespaceMutation) => Self::NamespaceMutation,
            Err(SysErr::GuestUnwind) => Self::GuestUnwind,
            Err(SysErr::Restart) => Self::Restart,
            Err(SysErr::RestartNoIntr) => Self::RestartNoIntr,
            Err(SysErr::RestartNoHand) => Self::RestartNoHand,
            Err(SysErr::RestartBlock) => Self::RestartBlock,
        }
    }
}
