//! Native clear-TID and futex syscall translation into WLK.

use std::io;

use wlk_abi::{FutexOp, S32Ptr, U32Ptr};
use wlk_syscalls::Syscall;

use crate::{BridgeMemory, newfd::Translation, platform::Request};

const FUTEX_WAIT: i32 = FutexOp::FUTEX_WAIT.0;
const FUTEX_WAKE: i32 = FutexOp::FUTEX_WAKE.0;
const FUTEX_REQUEUE: i32 = FutexOp::FUTEX_REQUEUE.0;
const FUTEX_CMP_REQUEUE: i32 = FutexOp::FUTEX_CMP_REQUEUE.0;
const FUTEX_WAIT_BITSET: i32 = FutexOp::FUTEX_WAIT_BITSET.0;
const FUTEX_WAKE_BITSET: i32 = FutexOp::FUTEX_WAKE_BITSET.0;

/// Translate `set_tid_address` and supported non-PI futex calls into WLK syscalls.
///
/// Absolute bitset deadlines are host `CLOCK_MONOTONIC` (or `CLOCK_REALTIME`) values, which is
/// also the domain of the WLK host clock ([`crate::clock::NativeHost`]).
pub(super) fn translate(request: Request, memory: &mut BridgeMemory) -> Option<Translation> {
    match translate_call(request, memory) {
        Ok(Ok(Some(call))) => Some(Translation::Call(call)),
        Ok(Ok(None)) => None,
        Ok(Err(errno)) => Some(Translation::Return(errno)),
        Err(_) => Some(Translation::Return(-(libc::EFAULT as i64))),
    }
}

fn translate_call(
    request: Request,
    memory: &mut BridgeMemory,
) -> io::Result<Result<Option<Syscall>, i64>> {
    if request.nr == libc::SYS_set_tid_address {
        let tidptr = if request.args[0] == 0 {
            0
        } else {
            memory.map_alias(request.args[0], 4, true, true)?
        };
        return Ok(Ok(Some(Syscall::SetTidAddress {
            tidptr: S32Ptr::new(tidptr),
        })));
    }
    if request.nr != libc::SYS_futex {
        return Ok(Ok(None));
    }

    let args = request.args;
    let raw_op = args[1] as i32;
    let command = raw_op & FutexOp::FUTEX_CMD_MASK.0;
    if !matches!(
        command,
        FUTEX_WAIT
            | FUTEX_WAKE
            | FUTEX_REQUEUE
            | FUTEX_CMP_REQUEUE
            | FUTEX_WAIT_BITSET
            | FUTEX_WAKE_BITSET
    ) {
        return Ok(Ok(None));
    }

    // Linux rejects unaligned futex words; map_alias would otherwise hand WLK an aligned alias.
    let einval = Err(-(libc::EINVAL as i64));
    if !args[0].is_multiple_of(4) {
        return Ok(einval);
    }
    if matches!(command, FUTEX_REQUEUE | FUTEX_CMP_REQUEUE) && !args[4].is_multiple_of(4) {
        return Ok(einval);
    }

    let uaddr = map_futex_word(memory, args[0])?;
    let uaddr2 = if matches!(command, FUTEX_REQUEUE | FUTEX_CMP_REQUEUE) {
        map_futex_word(memory, args[4])?
    } else {
        0
    };
    let utime = if matches!(command, FUTEX_WAIT | FUTEX_WAIT_BITSET) {
        if args[3] == 0 {
            0
        } else {
            memory.map(
                args[3],
                std::mem::size_of::<wlk_abi::KernelTimespec>(),
                true,
                false,
            )?
        }
    } else if matches!(command, FUTEX_REQUEUE | FUTEX_CMP_REQUEUE) {
        args[3] as u32
    } else {
        0
    };

    Ok(Ok(Some(Syscall::FutexTime64 {
        uaddr: U32Ptr::new(uaddr),
        op: FutexOp(raw_op),
        val: args[2] as u32,
        utime,
        uaddr2: U32Ptr::new(uaddr2),
        val3: args[5] as u32,
    })))
}

fn map_futex_word(memory: &mut BridgeMemory, native: u64) -> io::Result<u32> {
    if native == 0 {
        Ok(0)
    } else {
        memory.map_alias(native, 4, true, true)
    }
}
