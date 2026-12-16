//! Native Linux system-information and process-attribute syscalls translated to WLK.
//!
//! `struct utsname`, the capability header and data, and CPU affinity masks share their
//! x86_64 layout with WLK and map in place. `struct sysinfo` and `struct rusage` use native
//! 64-bit longs, so WLK fills a local scratch copy that a fixup widens.

use wlk_abi::{
    GuestLayout, GuestPtr, GuestPtrMut, NewUtsnamePtr, Pid, PrctlOption, PrioWhich, RlimitResource,
    Rusage, RusagePtr, RusageWho, Sysinfo, SysinfoPtr, UlongArray, UserCapDataArray,
    UserCapHeaderPtr,
};
use wlk_syscalls::Syscall;

use crate::{BridgeMemory, cputime, newfd::Translation, platform::Request};

const UTSNAME_BYTES: usize = 390;
const UTS_FIELD_BYTES: usize = 65;
const UTS_MACHINE_OFFSET: u64 = 4 * UTS_FIELD_BYTES as u64;
const CAP_HEADER_BYTES: usize = 8;
/// `_LINUX_CAPABILITY_VERSION_3` reads and writes two 12-byte data entries.
const CAP_DATA_BYTES: usize = 24;
/// Task names, `TASK_COMM_LEN`.
const COMM_BYTES: usize = 16;
const NATIVE_SYSINFO_BYTES: usize = 112;
const NATIVE_RUSAGE_BYTES: usize = 144;
const NATIVE_LONG: u32 = 8;
const RLIMIT_BYTES: usize = 16;

pub(super) fn translate(request: Request, memory: &mut BridgeMemory) -> Option<Translation> {
    let a = request.args;
    let call = match request.nr {
        libc::SYS_uname => map(memory, a[0], UTSNAME_BYTES, false).map(|name| {
            let native = a[0];
            memory.after(move |memory, raw| {
                // WLK names its own wasm32 machine; the guest's instructions are x86_64.
                let mut machine = [0u8; UTS_FIELD_BYTES];
                machine[..6].copy_from_slice(b"x86_64");
                let field = native + UTS_MACHINE_OFFSET;
                if crate::write_remote(memory.pid(), field, &machine) {
                    raw
                } else {
                    -(libc::EFAULT as i64)
                }
            });
            Syscall::Uname {
                name: NewUtsnamePtr::new(name),
            }
        }),
        libc::SYS_capget => {
            let header = map(memory, a[0], CAP_HEADER_BYTES, true);
            let data = map(memory, a[1], CAP_DATA_BYTES, false);
            header.zip(data).map(|(header, data)| Syscall::Capget {
                header: UserCapHeaderPtr::new(header),
                dataptr: UserCapDataArray::new(data),
            })
        }
        // Linux requires whole native longs; WLK only checks its own 4-byte words.
        libc::SYS_sched_getaffinity if !a[1].is_multiple_of(u64::from(NATIVE_LONG)) => {
            return Some(Translation::Return(-(libc::EINVAL as i64)));
        }
        libc::SYS_sched_getaffinity => sched_getaffinity(memory, a),
        libc::SYS_sysinfo => widened(memory, a[0], NATIVE_SYSINFO_BYTES, Sysinfo::SIZE, sysinfo)
            .map(|info| Syscall::Sysinfo {
                info: SysinfoPtr::new(info),
            }),
        libc::SYS_getrusage if matches!(a[0] as i32, libc::RUSAGE_SELF | libc::RUSAGE_THREAD) => {
            return Some(Translation::Return(own_rusage(memory, a[0] as i32, a[1])));
        }
        // TODO(native): RUSAGE_CHILDREN comes from WLK, which charges the supervisor's time.
        libc::SYS_getrusage => widened(memory, a[1], NATIVE_RUSAGE_BYTES, Rusage::SIZE, rusage)
            .map(|ru| Syscall::Getrusage {
                who: RusageWho(a[0] as i32),
                ru: RusagePtr::new(ru),
            }),
        libc::SYS_prctl => return prctl(memory, a),
        // `struct rlimit64` is two 64-bit words natively and in WLK.
        libc::SYS_prlimit64 => {
            let new = map(memory, a[2], RLIMIT_BYTES, true);
            let old = map(memory, a[3], RLIMIT_BYTES, false);
            new.zip(old).map(|(new, old)| Syscall::Prlimit64 {
                pid: a[0] as Pid,
                resource: RlimitResource(a[1] as i32),
                new_rlim: GuestPtr::new(new),
                old_rlim: GuestPtrMut::new(old),
            })
        }
        libc::SYS_getpriority => Some(Syscall::Getpriority {
            which: PrioWhich(a[0] as i32),
            who: a[1] as i32,
        }),
        libc::SYS_setpriority => Some(Syscall::Setpriority {
            which: PrioWhich(a[0] as i32),
            who: a[1] as i32,
            niceval: a[2] as i32,
        }),
        libc::SYS_getresuid | libc::SYS_getresgid => {
            let ids = [a[0], a[1], a[2]].map(|id| map(memory, id, 4, false));
            match ids {
                [Some(r), Some(e), Some(s)] if request.nr == libc::SYS_getresuid => {
                    Some(Syscall::Getresuid {
                        ruidp: GuestPtrMut::new(r),
                        euidp: GuestPtrMut::new(e),
                        suidp: GuestPtrMut::new(s),
                    })
                }
                [Some(r), Some(e), Some(s)] => Some(Syscall::Getresgid {
                    rgidp: GuestPtrMut::new(r),
                    egidp: GuestPtrMut::new(e),
                    sgidp: GuestPtrMut::new(s),
                }),
                _ => None,
            }
        }
        _ => return None,
    };
    Some(match call {
        Some(call) => Translation::Call(call),
        None => Translation::Return(-(libc::EFAULT as i64)),
    })
}

/// WLK reports a size in 4-byte words; native masks are counted in 8-byte longs, so the result
/// is rounded up to whole longs and the extra bytes are zeroed, as Linux does.
fn sched_getaffinity(memory: &mut BridgeMemory, a: [u64; 6]) -> Option<Syscall> {
    let len = a[1].min(crate::MAX_TRANSFER as u64) as u32;
    let mask = map(memory, a[2], len as usize, false)?;
    let native = a[2];
    memory.after(move |memory, raw| {
        let rounded = (raw as u64).next_multiple_of(u64::from(NATIVE_LONG));
        if rounded > raw as u64 && rounded <= u64::from(len) {
            let zeros = vec![0; (rounded - raw as u64) as usize];
            if !crate::write_remote(memory.pid(), native + raw as u64, &zeros) {
                return -(libc::EFAULT as i64);
            }
        }
        rounded as i64
    });
    Some(Syscall::SchedGetaffinity {
        pid: a[0] as Pid,
        len,
        user_mask_ptr: UlongArray::new(mask),
    })
}

/// The `prctl` options common runtimes use at startup. Others keep returning `ENOSYS`.
fn prctl(memory: &mut BridgeMemory, a: [u64; 6]) -> Option<Translation> {
    let option = a[0] as i32;
    let arg2 = match option {
        libc::PR_SET_NAME => map(memory, a[1], COMM_BYTES, true),
        libc::PR_GET_NAME => map(memory, a[1], COMM_BYTES, false),
        libc::PR_GET_PDEATHSIG => map(memory, a[1], 4, false),
        libc::PR_SET_PDEATHSIG
        | libc::PR_GET_DUMPABLE
        | libc::PR_SET_DUMPABLE
        | libc::PR_SET_NO_NEW_PRIVS
        | libc::PR_GET_NO_NEW_PRIVS
        | libc::PR_CAPBSET_READ => Some(a[1].min(u64::from(u32::MAX)) as u32),
        _ => return None,
    };
    Some(match arg2 {
        Some(arg2) => Translation::Call(Syscall::Prctl {
            option: PrctlOption(option),
            arg2,
            arg3: a[2] as u32,
            arg4: a[3] as u32,
            arg5: a[4] as u32,
        }),
        None => Translation::Return(-(libc::EFAULT as i64)),
    })
}

/// Map a WLK-layout scratch output and register a fixup that writes its widened native form.
fn widened(
    memory: &mut BridgeMemory,
    native: u64,
    native_len: usize,
    wlk_len: usize,
    widen: fn(&[u8]) -> Option<Vec<u8>>,
) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let addr = memory.map_scratch(vec![0; wlk_len], true).ok()?;
    memory.after(move |memory, raw| {
        let bytes = widen(&memory.scratch(addr));
        match bytes {
            Some(bytes) if bytes.len() == native_len => {
                if crate::write_remote(memory.pid(), native, &bytes) {
                    raw
                } else {
                    -(libc::EFAULT as i64)
                }
            }
            _ => -(libc::EIO as i64),
        }
    });
    Some(addr)
}

fn sysinfo(bytes: &[u8]) -> Option<Vec<u8>> {
    let info = Sysinfo::read_from(bytes)?;
    let mut out = Vec::with_capacity(NATIVE_SYSINFO_BYTES);
    out.extend_from_slice(&i64::from(info.uptime).to_le_bytes());
    for value in info.loads.into_iter().chain([
        info.totalram,
        info.freeram,
        info.sharedram,
        info.bufferram,
        info.totalswap,
        info.freeswap,
    ]) {
        out.extend_from_slice(&u64::from(value).to_le_bytes());
    }
    out.extend_from_slice(&info.procs.to_le_bytes());
    out.extend_from_slice(&[0; 6]); // pad, then alignment for totalhigh
    out.extend_from_slice(&u64::from(info.totalhigh).to_le_bytes());
    out.extend_from_slice(&u64::from(info.freehigh).to_le_bytes());
    out.extend_from_slice(&info.mem_unit.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // tail padding
    Some(out)
}

pub(crate) fn rusage(bytes: &[u8]) -> Option<Vec<u8>> {
    let ru = Rusage::read_from(bytes)?;
    let mut out = Vec::with_capacity(NATIVE_RUSAGE_BYTES);
    for value in [
        ru.ru_utime.tv_sec,
        ru.ru_utime.tv_usec,
        ru.ru_stime.tv_sec,
        ru.ru_stime.tv_usec,
        ru.ru_maxrss,
        ru.ru_ixrss,
        ru.ru_idrss,
        ru.ru_isrss,
        ru.ru_minflt,
        ru.ru_majflt,
        ru.ru_nswap,
        ru.ru_inblock,
        ru.ru_oublock,
        ru.ru_msgsnd,
        ru.ru_msgrcv,
        ru.ru_nsignals,
        ru.ru_nvcsw,
        ru.ru_nivcsw,
    ] {
        out.extend_from_slice(&i64::from(value).to_le_bytes());
    }
    Some(out)
}

/// `getrusage(RUSAGE_SELF | RUSAGE_THREAD)` from the tracee's own accounting.
fn own_rusage(memory: &BridgeMemory, who: i32, native: u64) -> i64 {
    let tgid = memory.tgid();
    let thread = (who == libc::RUSAGE_THREAD).then(|| memory.pid());
    let Some(stat) = cputime::stat(tgid, thread) else {
        return -(libc::EINVAL as i64);
    };
    let timeval = |ticks: u64| {
        let time = cputime::ticks_to_duration(ticks);
        [time.as_secs() as i64, i64::from(time.subsec_micros())]
    };
    let mut fields = [0i64; 18];
    fields[0..2].copy_from_slice(&timeval(stat.utime));
    fields[2..4].copy_from_slice(&timeval(stat.stime));
    fields[4] = cputime::max_rss_kb(tgid) as i64;
    fields[8] = stat.minflt as i64;
    fields[9] = stat.majflt as i64;
    let bytes: Vec<u8> = fields
        .iter()
        .flat_map(|field| field.to_le_bytes())
        .collect();
    if crate::write_remote(memory.pid(), native, &bytes) {
        0
    } else {
        -(libc::EFAULT as i64)
    }
}

fn map(memory: &mut BridgeMemory, native: u64, len: usize, read: bool) -> Option<u32> {
    if native == 0 {
        Some(0)
    } else {
        memory.map(native, len, read, true).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widened_layouts_match_the_native_structs() {
        let info = sysinfo(&[0; Sysinfo::SIZE]).unwrap();
        assert_eq!(info.len(), std::mem::size_of::<libc::sysinfo>());
        let ru = rusage(&[0; Rusage::SIZE]).unwrap();
        assert_eq!(ru.len(), std::mem::size_of::<libc::rusage>());

        let mut wlk = vec![0u8; Sysinfo::SIZE];
        wlk[0..4].copy_from_slice(&7i32.to_le_bytes()); // uptime
        wlk[16..20].copy_from_slice(&9u32.to_le_bytes()); // totalram
        let info = sysinfo(&wlk).unwrap();
        let native: libc::sysinfo = unsafe { std::ptr::read_unaligned(info.as_ptr().cast()) };
        assert_eq!((native.uptime, native.totalram), (7, 9));
    }
}
