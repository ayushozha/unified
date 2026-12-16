//! Native `sendmsg`/`recvmsg` and their `mmsg` forms for WLK sockets.
//!
//! The native x86_64 `struct msghdr` is 56 bytes with 64-bit pointers and lengths, its
//! `struct iovec` 16 bytes, and `struct cmsghdr` 16 bytes with 8-byte `CMSG_ALIGN`. WLK's are
//! 28, 8 and 12 bytes with 4-byte alignment. Headers, iovec tables and control messages are
//! rebuilt in local scratch; names and payload buffers map in place.

use std::io;

use wlk_abi::{Fd, KernelTimespecPtr, MmsghdrArray, MsgFlags, UserMsghdrPtr};
use wlk_syscalls::Syscall;

use crate::{BridgeMemory, newfd::Translation, platform::Request};

const NATIVE_MSGHDR: usize = 56;
const NATIVE_MMSGHDR: usize = 64;
const WLK_MSGHDR: usize = 28;
const WLK_MMSGHDR: usize = 32;
const NATIVE_CMSG_HDR: usize = 16;
const WLK_CMSG_HDR: usize = 12;
const SOCKADDR_MAX: u32 = 128;
/// Linux's `UIO_MAXIOV`, which also bounds the `mmsg` vector length.
const UIO_MAXIOV: u64 = 1024;
/// Linux bounds control data by `optmem_max`; this is its usual default.
const CONTROL_MAX: u64 = 128 * 1024;
const TIMESPEC_BYTES: usize = 16;

pub(super) fn translate(request: Request, memory: &mut BridgeMemory) -> Option<Translation> {
    let a = request.args;
    let fd = Fd(a[0] as i32);
    let result = match request.nr {
        libc::SYS_sendmsg => single(memory, request.pid, a[1], false).map(|msg| Syscall::Sendmsg {
            fd,
            msg: wlk_abi::ConstUserMsghdrPtr::new(msg),
            flags: MsgFlags(a[2] as u32),
        }),
        libc::SYS_recvmsg => single(memory, request.pid, a[1], true).map(|msg| Syscall::Recvmsg {
            fd,
            msg: UserMsghdrPtr::new(msg),
            flags: MsgFlags(a[2] as u32),
        }),
        libc::SYS_sendmmsg => {
            vector(memory, request.pid, a[1], a[2], false).map(|(mmsg, vlen)| Syscall::Sendmmsg {
                fd,
                mmsg: MmsghdrArray::new(mmsg),
                vlen,
                flags: MsgFlags(a[3] as u32),
            })
        }
        libc::SYS_recvmmsg => {
            vector(memory, request.pid, a[1], a[2], true).and_then(|(mmsg, vlen)| {
                let timeout = if a[4] == 0 {
                    0
                } else {
                    memory
                        .map(a[4], TIMESPEC_BYTES, true, true)
                        .map_err(|_| -(libc::EFAULT as i64))?
                };
                Ok(Syscall::RecvmmsgTime64 {
                    fd,
                    mmsg: MmsghdrArray::new(mmsg),
                    vlen,
                    flags: MsgFlags(a[3] as u32),
                    timeout: KernelTimespecPtr::new(timeout),
                })
            })
        }
        _ => return None,
    };
    Some(match result {
        Ok(call) => Translation::Call(call),
        Err(errno) => Translation::Return(errno),
    })
}

/// One native msghdr as a WLK msghdr in scratch; WLK writes the received header back to it.
fn single(
    memory: &mut BridgeMemory,
    pid: libc::pid_t,
    native: u64,
    recv: bool,
) -> Result<u32, i64> {
    let hdr = NativeMsghdr::read(pid, native)?;
    let wlk = hdr.to_wlk(memory, pid, recv)?;
    let addr = memory.map_scratch(wlk, recv).map_err(efault)?;
    if recv {
        memory.after(move |memory, raw| {
            let wlk = memory.scratch(addr);
            write_back(memory, native, &hdr, &wlk).map_or_else(|errno| errno, |()| raw)
        });
    }
    Ok(addr)
}

/// A native mmsghdr array as a WLK one. WLK writes each `msg_len`, and for receives each
/// header, for the messages it handled; the fixup copies those back.
fn vector(
    memory: &mut BridgeMemory,
    pid: libc::pid_t,
    native: u64,
    vlen: u64,
    recv: bool,
) -> Result<(u32, u32), i64> {
    let vlen = vlen.min(UIO_MAXIOV) as usize;
    let mut headers = Vec::with_capacity(vlen);
    let mut wlk = Vec::with_capacity(vlen * WLK_MMSGHDR);
    for index in 0..vlen {
        let at = native + (index * NATIVE_MMSGHDR) as u64;
        let hdr = NativeMsghdr::read(pid, at)?;
        wlk.extend_from_slice(&hdr.to_wlk(memory, pid, recv)?);
        wlk.extend_from_slice(&0u32.to_le_bytes());
        headers.push(hdr);
    }
    let addr = if vlen == 0 {
        0
    } else {
        memory.map_scratch(wlk, true).map_err(efault)?
    };
    memory.after(move |memory, raw| {
        let wlk = memory.scratch(addr);
        for (index, hdr) in headers.iter().enumerate().take(raw as usize) {
            let entry = &wlk[index * WLK_MMSGHDR..(index + 1) * WLK_MMSGHDR];
            let at = native + (index * NATIVE_MMSGHDR) as u64;
            if recv && let Err(errno) = write_back(memory, at, hdr, &entry[..WLK_MSGHDR]) {
                return errno;
            }
            if !crate::write_remote(memory.pid(), at + NATIVE_MSGHDR as u64, &entry[28..32]) {
                return -(libc::EFAULT as i64);
            }
        }
        raw
    });
    Ok((addr, vlen as u32))
}

#[derive(Clone, Copy, Debug)]
struct NativeMsghdr {
    name: u64,
    namelen: u32,
    iov: u64,
    iovlen: u64,
    control: u64,
    controllen: u64,
}

impl NativeMsghdr {
    fn read(pid: libc::pid_t, native: u64) -> Result<Self, i64> {
        let mut bytes = [0u8; NATIVE_MSGHDR];
        if !crate::read_remote(pid, native, &mut bytes) {
            return Err(-(libc::EFAULT as i64));
        }
        let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        Ok(Self {
            name: u64_at(0),
            namelen: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            iov: u64_at(16),
            iovlen: u64_at(24),
            control: u64_at(32),
            controllen: u64_at(40),
        })
    }

    fn to_wlk(
        self,
        memory: &mut BridgeMemory,
        pid: libc::pid_t,
        recv: bool,
    ) -> Result<Vec<u8>, i64> {
        if self.iovlen > UIO_MAXIOV {
            return Err(-(libc::EMSGSIZE as i64));
        }
        // `__copy_msghdr`: a negative length is EINVAL, a longer one is cut to
        // `sizeof(struct sockaddr_storage)`, and a null name has none.
        if self.name != 0 && (self.namelen as i32) < 0 {
            return Err(-(libc::EINVAL as i64));
        }
        let namelen = self.namelen.min(SOCKADDR_MAX);
        let name = if self.name == 0 {
            0
        } else {
            memory
                .map(self.name, namelen as usize, !recv, recv)
                .map_err(efault)?
        };
        let iov = map_iovec_table(memory, pid, self.iov, self.iovlen as usize, recv)
            .map_err(efault)??;
        let (control, controllen) = self.control_to_wlk(memory, pid, recv)?;
        let mut wlk = Vec::with_capacity(WLK_MSGHDR);
        for value in [
            name,
            namelen,
            iov,
            self.iovlen as u32,
            control,
            controllen,
            0,
        ] {
            wlk.extend_from_slice(&value.to_le_bytes());
        }
        Ok(wlk)
    }

    fn control_to_wlk(
        &self,
        memory: &mut BridgeMemory,
        pid: libc::pid_t,
        recv: bool,
    ) -> Result<(u32, u32), i64> {
        if self.control == 0 || self.controllen == 0 {
            return Ok((0, 0));
        }
        let len = self.controllen.min(CONTROL_MAX) as usize;
        if recv {
            // One native header is 4 bytes larger, so a single SCM_RIGHTS message carries the
            // same number of descriptors in both layouts.
            let wlk_len = len.saturating_sub(NATIVE_CMSG_HDR - WLK_CMSG_HDR);
            let addr = memory.map_scratch(vec![0; wlk_len], true).map_err(efault)?;
            return Ok((addr, wlk_len as u32));
        }
        let mut native = vec![0u8; len];
        if !crate::read_remote(pid, self.control, &mut native) {
            return Err(-(libc::EFAULT as i64));
        }
        let wlk = native_cmsgs_to_wlk(&native)?;
        let wlk_len = wlk.len() as u32;
        let addr = memory.map_local(wlk).map_err(efault)?;
        Ok((addr, wlk_len))
    }
}

/// Copy a received WLK header's name length, control messages and flags to the native msghdr.
fn write_back(
    memory: &BridgeMemory,
    native: u64,
    hdr: &NativeMsghdr,
    wlk: &[u8],
) -> Result<(), i64> {
    let u32_at = |at: usize| u32::from_le_bytes(wlk[at..at + 4].try_into().unwrap());
    let (namelen, control, controllen, mut flags) = (u32_at(4), u32_at(16), u32_at(20), u32_at(24));
    let wlk_control = if control == 0 {
        Vec::new()
    } else {
        let mut bytes = memory.scratch(control);
        bytes.truncate(controllen as usize);
        bytes
    };
    let Converted {
        native: cmsgs,
        truncated,
        unfit,
    } = wlk_cmsgs_to_native(&wlk_control, hdr.controllen as usize);
    if truncated {
        flags |= MsgFlags::MSG_CTRUNC.0;
    }
    unfit.into_iter().for_each(|fd| memory.close_later(fd));
    let pid = memory.pid();
    let ok = crate::write_remote(pid, native + 8, &namelen.to_le_bytes())
        && (cmsgs.is_empty() || crate::write_remote(pid, hdr.control, &cmsgs))
        && crate::write_remote(pid, native + 40, &(cmsgs.len() as u64).to_le_bytes())
        && crate::write_remote(pid, native + 48, &flags.to_le_bytes());
    if ok {
        Ok(())
    } else {
        Err(-(libc::EFAULT as i64))
    }
}

fn native_cmsgs_to_wlk(native: &[u8]) -> Result<Vec<u8>, i64> {
    let mut wlk = Vec::new();
    let mut at = 0;
    while at + NATIVE_CMSG_HDR <= native.len() {
        let len = u64::from_le_bytes(native[at..at + 8].try_into().unwrap()) as usize;
        if len < NATIVE_CMSG_HDR || at + len > native.len() {
            return Err(-(libc::EINVAL as i64));
        }
        let data = &native[at + NATIVE_CMSG_HDR..at + len];
        wlk.extend_from_slice(&((WLK_CMSG_HDR + data.len()) as u32).to_le_bytes());
        wlk.extend_from_slice(&native[at + 8..at + 16]); // level and type
        wlk.extend_from_slice(data);
        wlk.resize(wlk.len().next_multiple_of(4), 0);
        at += len.next_multiple_of(8);
    }
    Ok(wlk)
}

/// The native form of WLK's received control messages in `space` bytes.
struct Converted {
    native: Vec<u8>,
    truncated: bool,
    /// Received descriptors that did not fit; Linux never installs those (`scm_detach_fds`).
    unfit: Vec<i32>,
}

fn wlk_cmsgs_to_native(wlk: &[u8], space: usize) -> Converted {
    let mut out = Converted {
        native: Vec::new(),
        truncated: false,
        unfit: Vec::new(),
    };
    let mut at = 0;
    while at + WLK_CMSG_HDR <= wlk.len() {
        let len = u32::from_le_bytes(wlk[at..at + 4].try_into().unwrap()) as usize;
        if len < WLK_CMSG_HDR || at + len > wlk.len() {
            break;
        }
        let kind = &wlk[at + 4..at + 12];
        let mut data = &wlk[at + WLK_CMSG_HDR..at + len];
        at += len.next_multiple_of(4);
        let room = space.saturating_sub(out.native.len() + NATIVE_CMSG_HDR);
        if out.truncated || data.len() > room {
            out.truncated = true;
            if !is_rights(kind) {
                continue;
            }
            // As many descriptors as fit stay in the message; the rest are closed.
            let fit = if out.native.len() + NATIVE_CMSG_HDR <= space {
                room / 4 * 4
            } else {
                0
            };
            let fit = fit.min(data.len());
            out.unfit.extend(
                data[fit..]
                    .chunks_exact(4)
                    .map(|fd| i32::from_le_bytes(fd.try_into().unwrap())),
            );
            data = &data[..fit];
            if data.is_empty() {
                continue;
            }
        }
        let native_len = NATIVE_CMSG_HDR + data.len();
        out.native
            .extend_from_slice(&(native_len as u64).to_le_bytes());
        out.native.extend_from_slice(kind);
        out.native.extend_from_slice(data);
        // The last message's padding is only written when it fits, as with CMSG_SPACE.
        let padded = out.native.len().next_multiple_of(8);
        if padded <= space {
            out.native.resize(padded, 0);
        }
    }
    out
}

fn is_rights(kind: &[u8]) -> bool {
    let level = i32::from_le_bytes(kind[0..4].try_into().unwrap());
    let kind = i32::from_le_bytes(kind[4..8].try_into().unwrap());
    level == libc::SOL_SOCKET && kind == libc::SCM_RIGHTS
}

/// Map a native iovec table of `count` entries as a WLK one; each buffer maps in place.
pub(crate) fn map_iovec_table(
    memory: &mut BridgeMemory,
    pid: libc::pid_t,
    table: u64,
    count: usize,
    writable: bool,
) -> io::Result<Result<u32, i64>> {
    let mut native = vec![0u8; count * 16];
    if !native.is_empty() && !crate::read_remote(pid, table, &mut native) {
        return Ok(Err(-(libc::EFAULT as i64)));
    }
    let mut compat = Vec::with_capacity(count * 8);
    let mut budget = crate::MAX_TRANSFER;
    for entry in native.chunks_exact(16) {
        let base = u64::from_le_bytes(entry[0..8].try_into().expect("iovec base"));
        let requested = u64::from_le_bytes(entry[8..16].try_into().expect("iovec length"));
        let len = crate::bounded_len(requested).min(budget);
        budget -= len;
        let addr = memory.map(base, len, !writable, writable)?;
        compat.extend_from_slice(&addr.to_le_bytes());
        compat.extend_from_slice(&(len as u32).to_le_bytes());
    }
    Ok(Ok(memory.map_local(compat)?))
}

fn efault(_: io::Error) -> i64 {
    -(libc::EFAULT as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native_rights(fds: &[i32]) -> Vec<u8> {
        let mut bytes = ((NATIVE_CMSG_HDR + 4 * fds.len()) as u64)
            .to_le_bytes()
            .to_vec();
        bytes.extend_from_slice(&libc::SOL_SOCKET.to_le_bytes());
        bytes.extend_from_slice(&libc::SCM_RIGHTS.to_le_bytes());
        fds.iter()
            .for_each(|fd| bytes.extend_from_slice(&fd.to_le_bytes()));
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes
    }

    #[test]
    fn control_messages_round_trip_between_layouts() {
        let native = native_rights(&[3, 4, 5]);
        let wlk = native_cmsgs_to_wlk(&native).unwrap();
        assert_eq!(wlk.len(), WLK_CMSG_HDR + 12);
        assert_eq!(u32::from_le_bytes(wlk[0..4].try_into().unwrap()), 24);
        let back = wlk_cmsgs_to_native(&wlk, native.len());
        assert!(!back.truncated && back.unfit.is_empty());
        assert_eq!(back.native, native);
    }

    #[test]
    fn a_native_buffer_too_small_truncates() {
        let wlk = native_cmsgs_to_wlk(&native_rights(&[3])).unwrap();
        let back = wlk_cmsgs_to_native(&wlk, NATIVE_CMSG_HDR);
        assert!(back.truncated);
        assert!(back.native.is_empty());
        assert_eq!(back.unfit, [3]);
    }

    #[test]
    fn descriptors_that_do_not_fit_are_cut_from_the_message() {
        let wlk = native_cmsgs_to_wlk(&native_rights(&[3, 4, 5])).unwrap();
        // Room for the header and two descriptors.
        let back = wlk_cmsgs_to_native(&wlk, NATIVE_CMSG_HDR + 8);
        assert!(back.truncated);
        assert_eq!(back.native, native_rights(&[3, 4]));
        assert_eq!(back.unfit, [5]);
    }

    #[test]
    fn malformed_native_lengths_are_rejected() {
        let mut native = native_rights(&[3]);
        native[0] = 4;
        assert_eq!(native_cmsgs_to_wlk(&native), Err(-(libc::EINVAL as i64)));
    }
}
