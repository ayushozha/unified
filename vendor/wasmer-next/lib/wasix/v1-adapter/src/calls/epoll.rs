//! `epoll_create`, `epoll_ctl`, `epoll_wait` over Linux's epoll.
//!
//! v1's `epoll_data` (pointer, descriptor and two more words, 24 bytes) does not fit Linux's
//! 64-bit `epoll_data`, so the compat layer keeps the guest's data in a side table and the
//! kernel's item carries a handle to it. The table belongs to the set's open file: it hangs off
//! the descriptor's [`Record`](crate::rights::Record), which every descriptor of the set shares
//! (mio `dup`s its set and registers through the copy while it waits on the original; a fork
//! child shares its parent's sets), and goes with the last of them, as the kernel's items do.

use crate::abi::fs::Rights;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use wasmer::RuntimeError;
use wlk_abi::{
    EpollCreateFlags, EpollCtlOp, EpollData as LinuxData, EpollEvent as LinuxEvent, EpollEvents,
    Fd, GuestLayout, GuestPtr, GuestPtrMut, KernelTimespec,
};
use wlk_syscalls::{Control, DescriptorUpdate, SysErr, Syscalls};

use crate::{
    abi::{
        Errno,
        sock::{EpollCtl, EpollData, EpollEvent, EpollType},
    },
    shim::{self, Env},
};

/// v1 event bits and their Linux counterparts.
const BITS: [(EpollType, EpollEvents); 8] = [
    (EpollType::EPOLLIN, EpollEvents::EPOLLIN),
    (EpollType::EPOLLOUT, EpollEvents::EPOLLOUT),
    (EpollType::EPOLLRDHUP, EpollEvents::EPOLLRDHUP),
    (EpollType::EPOLLPRI, EpollEvents::EPOLLPRI),
    (EpollType::EPOLLERR, EpollEvents::EPOLLERR),
    (EpollType::EPOLLHUP, EpollEvents::EPOLLHUP),
    (EpollType::EPOLLET, EpollEvents::EPOLLET),
    (EpollType::EPOLLONESHOT, EpollEvents::EPOLLONESHOT),
];

fn to_linux(events: EpollType) -> EpollEvents {
    let mut out = 0;
    for (v1, linux) in BITS {
        if events.0 & v1.0 != 0 {
            out |= linux.0;
        }
    }
    EpollEvents(out)
}

fn from_linux(events: EpollEvents) -> EpollType {
    let mut out = 0;
    for (v1, linux) in BITS {
        if events.0 & linux.0 != 0 {
            out |= v1.0;
        }
    }
    EpollType(out)
}

/// A registration's handle, the kernel item's data: the watched descriptor in the high half
/// (so that an item the table does not know still reports its descriptor) and a counter in the
/// low half (so that a re-registration never reuses a live handle).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Handle(u64);

impl Handle {
    fn fd(self) -> Fd {
        Fd((self.0 >> 32) as u32 as i32)
    }
}

/// The guest's data of every registration in one epoll set, by handle.
///
/// The index by watched descriptor serves `EPOLL_CTL_MOD`/`DEL`, which replace or drop the data
/// registered before. Committed records go with a MOD or DEL of their descriptor, or with the
/// set.
#[derive(Debug, Default)]
pub struct Table(Mutex<Registrations>);

#[derive(Debug, Default)]
struct Registrations {
    data: HashMap<Handle, EpollData>,
    index: HashMap<Fd, Handle>,
    next: u32,
    /// Records retired so far: replaced by `EPOLL_CTL_MOD` or dropped by `DEL`.
    retirements: u64,
    /// The `epoll_wait` calls in flight, by the count of retirements when each began.
    waits: BTreeMap<u64, usize>,
    /// Retired records, by retirement number, that a wait in flight may still need: as on
    /// Linux, an event harvested before a MOD or DEL carries the data it fired with, and tokio
    /// keeps a deregistered source alive for it until its next driver turn.
    retired: VecDeque<(u64, Handle)>,
}

impl Registrations {
    /// Drops `handle`'s record once no wait that began before now is in flight.
    fn retire(&mut self, handle: Handle) {
        self.retirements += 1;
        self.retired.push_back((self.retirements, handle));
        self.reclaim();
    }

    /// Drops the retired records that no wait in flight can still map.
    fn reclaim(&mut self) {
        let oldest = self.waits.keys().next().copied().unwrap_or(u64::MAX);
        while let Some(&(retirement, handle)) = self.retired.front()
            && retirement <= oldest
        {
            self.retired.pop_front();
            self.data.remove(&handle);
        }
    }
}

/// An `epoll_wait` in flight, from before its kernel call until its events are mapped.
struct Waiting<'a> {
    table: &'a Table,
    began: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut regs = self.table.0.lock().unwrap();
        if let Some(count) = regs.waits.get_mut(&self.began) {
            *count -= 1;
            if *count == 0 {
                regs.waits.remove(&self.began);
            }
        }
        regs.reclaim();
    }
}

struct Staged<'a> {
    table: &'a Table,
    handle: Option<Handle>,
}

impl Staged<'_> {
    fn commit(mut self, fd: Fd) {
        self.table.commit(fd, self.handle.take().unwrap());
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle {
            self.table.discard(handle);
        }
    }
}

impl Table {
    /// A fresh handle for `fd`.
    fn handle(&self, fd: Fd) -> Handle {
        let mut regs = self.0.lock().unwrap();
        regs.next = regs.next.wrapping_add(1);
        Handle(u64::from(fd.0 as u32) << 32 | u64::from(regs.next))
    }

    /// Records `data` under the fresh `handle` before the kernel's item carries it: the item
    /// can fire on another thread as soon as it exists, and an event whose data is missing
    /// reads as mio's `Token(0)`, which tokio drops as its own wakeup.
    fn stage(&self, handle: Handle, data: EpollData) -> Staged<'_> {
        self.0.lock().unwrap().data.insert(handle, data);
        Staged {
            table: self,
            handle: Some(handle),
        }
    }

    /// Drops an uncommitted handle.
    fn discard(&self, handle: Handle) {
        self.0.lock().unwrap().data.remove(&handle);
    }

    /// The kernel's item for `fd` now carries the staged `handle`; the record registered
    /// before retires.
    fn commit(&self, fd: Fd, handle: Handle) {
        let mut regs = self.0.lock().unwrap();
        if let Some(old) = regs.index.insert(fd, handle) {
            regs.retire(old);
        }
    }

    fn remove(&self, fd: Fd) {
        let mut regs = self.0.lock().unwrap();
        if let Some(old) = regs.index.remove(&fd) {
            regs.retire(old);
        }
    }

    /// Marks an `epoll_wait` in flight: what retires meanwhile stays until it ends.
    fn wait(&self) -> Waiting<'_> {
        let mut regs = self.0.lock().unwrap();
        let began = regs.retirements;
        *regs.waits.entry(began).or_default() += 1;
        Waiting { table: self, began }
    }

    /// The data registered under `handle`; just the descriptor if there is none (an item that
    /// no v1 `epoll_ctl` registered, such as one another process image added to the set).
    fn get(&self, handle: Handle) -> EpollData {
        self.0
            .lock()
            .unwrap()
            .data
            .get(&handle)
            .copied()
            .unwrap_or(EpollData {
                fd: handle.fd().0 as u32,
                ..EpollData::ZERO
            })
    }
}

/// The side table of the set `epfd` names. A set without one (not made by a v1 `epoll_create`,
/// such as one inherited from another process image) gets one on the captured slot, which
/// later dups share; other descriptors of the set that already exist do not, as attachments
/// are per slot. A conflicting update re-captures `operands`, the call's own descriptors.
async fn table<S: Syscalls + Control + Send + Sync + 'static>(
    frame: &crate::shim::Frame<'_, S>,
    epfd: Fd,
    operands: &[Fd],
) -> crate::errno::V1Result<Arc<Table>> {
    loop {
        let set = frame.bind_descriptors(&[epfd])?;
        let record = crate::rights::record(frame, epfd).await?;
        if let Some(table) = record.epoll {
            return Ok(table);
        }
        let table = Arc::<Table>::default();
        let attached = crate::rights::Record {
            epoll: Some(table.clone()),
            ..record
        };
        match frame
            .syscalls
            .replace_descriptor_attachment(frame.task, &set, epfd, attached.attachment())
            .map_err(SysErr::from)?
        {
            DescriptorUpdate::Replaced => return Ok(table),
            DescriptorUpdate::Conflict => frame.replace_descriptors(
                frame
                    .syscalls
                    .snapshot_descriptors(frame.task, operands)
                    .map_err(SysErr::from)?,
            ),
            DescriptorUpdate::Stale => return shim::fail(Errno::BADF),
        }
    }
}

pub(crate) async fn epoll_create<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    ro_fd: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        let rights = Rights::POLL_FD_READWRITE | Rights::FD_FDSTAT_SET_FLAGS;
        frame.install_descriptors(vec![
            crate::rights::Record {
                epoll: Some(Arc::default()),
                ..crate::rights::Record::new(rights, rights)
            }
            .attachment(),
        ])?;
        let fd = frame
            .syscalls
            .epoll_create1(&frame.caller(), EpollCreateFlags(0))
            .await?;
        frame.write(ro_fd as u32, &(fd.0 as u32)).await
    })
    .await
}

pub(crate) async fn epoll_ctl<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    epfd: i32,
    op: i32,
    fd: i32,
    event: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        crate::rights::require(
            frame,
            &[(Fd(epfd), Rights::empty()), (Fd(fd), Rights::empty())],
        )
        .await?;
        let (epfd, fd) = (Fd(epfd), Fd(fd));
        let op = match EpollCtl(op as u32) {
            EpollCtl::ADD | EpollCtl::ADD_WITX => EpollCtlOp::EPOLL_CTL_ADD,
            EpollCtl::MOD => EpollCtlOp::EPOLL_CTL_MOD,
            EpollCtl::DEL => EpollCtlOp::EPOLL_CTL_DEL,
            _ => return shim::fail(Errno::INVAL),
        };
        let table = table(frame, epfd, &[epfd, fd]).await?;
        let mut registered = None;
        let mut ptr = GuestPtr::NULL;
        if op != EpollCtlOp::EPOLL_CTL_DEL {
            let v1: EpollEvent = frame.read(event as u32).await?;
            let handle = table.handle(fd);
            let linux = LinuxEvent {
                events: to_linux(v1.events),
                data: LinuxData(handle.0.to_le_bytes()),
            };
            ptr = frame.mem.alloc(&linux)?;
            registered = Some(table.stage(handle, v1.data));
        }
        frame
            .syscalls
            .epoll_ctl(&frame.caller(), epfd, op, fd, ptr)
            .await?;
        match registered {
            Some(staged) => staged.commit(fd),
            None => table.remove(fd),
        }
        Ok(())
    })
    .await
}

/// `epoll_wait(epfd, events, maxevents, timeout, ro_nevents)`; `timeout` is in nanoseconds,
/// `u64::MAX` waits forever.
pub(crate) async fn epoll_wait<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    epfd: i32,
    events: i32,
    maxevents: i32,
    timeout: i64,
    ro_nevents: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        crate::rights::require(frame, &[(wlk_abi::Fd(epfd), Rights::POLL_FD_READWRITE)]).await?;
        let epfd = Fd(epfd);
        if maxevents <= 0 {
            return shim::fail(Errno::INVAL);
        }
        let buf = frame
            .mem
            .alloc_raw(maxevents as u32 * LinuxEvent::SIZE as u32, 8)?;
        let tsp = match timeout as u64 {
            u64::MAX => GuestPtr::NULL,
            ns => {
                let d = Duration::from_nanos(ns);
                let ts = KernelTimespec {
                    tv_sec: d.as_secs() as i64,
                    tv_nsec: i64::from(d.subsec_nanos()),
                };
                frame.mem.alloc(&ts)?
            }
        };
        // Before the kernel call: a MOD or DEL after it harvests must leave the data.
        let table = table(frame, epfd, &[epfd]).await?;
        let _waiting = table.wait();
        let n = frame
            .syscalls
            .epoll_pwait2(
                &frame.caller(),
                epfd,
                GuestPtrMut::new(buf),
                maxevents,
                tsp,
                GuestPtr::NULL,
                8,
            )
            .await?;
        for i in 0..n.max(0) as u32 {
            let linux: LinuxEvent = frame
                .mem
                .take(GuestPtrMut::new(buf + i * LinuxEvent::SIZE as u32));
            let event = EpollEvent {
                events: from_linux(linux.events),
                data: table.get(Handle(u64::from_le_bytes(linux.data.0))),
            };
            let addr = (events as u32).wrapping_add(i * EpollEvent::SIZE as u32);
            frame.write(addr, &event).await?;
        }
        frame.write(ro_nevents as u32, &(n.max(0) as u32)).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every v1 bit has its own Linux bit, and the translation is explicit both ways.
    #[test]
    fn event_bits_round_trip() {
        for (v1, linux) in BITS {
            assert_eq!(to_linux(v1), linux);
            assert_eq!(from_linux(linux), v1);
        }
        let all = EpollType(BITS.iter().fold(0, |acc, (v1, _)| acc | v1.0));
        assert_eq!(from_linux(to_linux(all)), all);
        assert_eq!(from_linux(EpollEvents::EPOLLNVAL), EpollType(0));
        // v1 numbers its bits differently from Linux.
        assert_ne!(EpollType::EPOLLRDHUP.0, EpollEvents::EPOLLRDHUP.0);
    }

    fn data(n: u32) -> EpollData {
        EpollData {
            ptr: n,
            fd: 5,
            data1: n + 1,
            data2: u64::from(n) << 40,
        }
    }

    /// The data follows the handle; a MOD replaces it and a DEL drops it.
    #[test]
    fn side_table() {
        let table = Table::default();
        let fd = Fd(5);
        let first = table.handle(fd);
        assert_eq!(first.fd(), fd);
        // Staged data is there before the kernel item that carries the handle exists.
        let staged = table.stage(first, data(1));
        assert_eq!(table.get(first), data(1));
        staged.commit(fd);
        let rejected = table.handle(fd);
        drop(table.stage(rejected, data(2)));
        assert_eq!(table.get(rejected).data2, 0);
        assert_eq!(table.get(first), data(1));

        // A MOD replaces the record: the old handle is gone, the new one has the new data.
        let second = table.handle(fd);
        assert_ne!(first, second);
        table.stage(second, data(2)).commit(fd);
        assert_eq!(table.get(second), data(2));
        assert_eq!(
            table.get(first),
            EpollData {
                fd: 5,
                ..EpollData::ZERO
            }
        );

        // An unknown handle still names its descriptor.
        let unknown = table.handle(Fd(9));
        assert_eq!(table.get(unknown).fd, 9);

        // A DEL drops it.
        table.remove(fd);
        assert_eq!(table.get(second).data2, 0);
        let regs = table.0.lock().unwrap();
        assert!(regs.data.is_empty() && regs.index.is_empty());
    }

    /// A record a MOD or DEL retires stays for the waits that began before, which may have
    /// harvested an event carrying it, and goes when the last of them ends.
    #[test]
    fn retired_data_outlives_the_waits_in_flight() {
        let table = Table::default();
        let fd = Fd(5);
        let first = table.handle(fd);
        table.stage(first, data(1)).commit(fd);

        let early = table.wait();
        // MOD: the old record stays for `early`, the new one is there for everyone.
        let second = table.handle(fd);
        table.stage(second, data(2)).commit(fd);
        let late = table.wait();
        assert_eq!(table.get(first), data(1));
        // DEL: likewise.
        table.remove(fd);
        assert_eq!(table.get(second), data(2));

        drop(early);
        // `late` began after the MOD, so `first` goes; it may still need `second`.
        assert_eq!(table.get(first).data2, 0);
        assert_eq!(table.get(second), data(2));
        drop(late);
        assert_eq!(table.get(second).data2, 0);
        let regs = table.0.lock().unwrap();
        assert!(regs.data.is_empty() && regs.index.is_empty());
        assert!(regs.retired.is_empty() && regs.waits.is_empty());
    }
}
