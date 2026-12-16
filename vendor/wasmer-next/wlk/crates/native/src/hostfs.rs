//! The hostfs driver: one WLK file per registered host object ([`crate::hostfd`]).
//!
//! It is mounted outside the guest's tree, and its root lists and resolves nothing: the adapter
//! opens each object's node directly ([`crate::hostfd::materialize`]), so no guest path leads
//! to a host object, and the permission bits let any guest user through. Every node is a
//! regular file to the VFS, which refuses to open socket inodes; the adapter reports host
//! sockets as sockets itself.

use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use wlk_abi::Errno;
use wlk_kernel::Kernel;
use wlk_vfs::{
    Attr, Device, DirSink, FileType, Filesystem, FsInfo, FsResult, Handle, NAME_MAX, NewNode, Node,
    OpenOptions, RenameMode, SetAttr, StatFs,
};
use wlk_wait::{PollMask, PollTable};

use crate::hostfd::{HostObject, Kind, registry};

const MAGIC: u32 = 0x776c_6b68; // "wlkh"
const BLOCK: u32 = 4096;
const ROOT_INO: u64 = 0;
/// A device in Linux's local/experimental major range, so no other filesystem has it; the
/// adapter recognises hostfs files by it.
pub(crate) const DEVICE: Device = Device {
    major: 244,
    minor: 0x4c4b,
};

pub(crate) struct HostFs {
    root: Arc<Root>,
}

impl HostFs {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            root: Arc::new(Root),
        })
    }
}

#[async_trait(?Send)]
impl Filesystem for HostFs {
    fn info(&self) -> FsInfo {
        FsInfo {
            name: "wlkhost",
            magic: MAGIC,
            name_max: NAME_MAX,
            read_only: false,
            dev: Some(DEVICE),
            has_btime: false,
            stable: true,
        }
    }

    fn root(&self) -> Arc<dyn Node> {
        self.root.clone()
    }

    async fn statfs(&self) -> FsResult<StatFs> {
        Ok(StatFs {
            block_size: BLOCK,
            fragment_size: BLOCK,
            name_max: NAME_MAX as u32,
            ..StatFs::default()
        })
    }
}

/// Mount hostfs outside the guest's mount tree, where no guest path reaches it.
pub(crate) fn mount(kernel: &Kernel) {
    registry().set_mount(kernel.vfs().kern_mount(HostFs::new()));
}

/// The hostfs node of a freshly registered object, for [`crate::hostfd::materialize`].
pub(crate) fn node(object: Arc<HostObject>) -> Arc<dyn Node> {
    Arc::new(Entry {
        id: object.id,
        object: std::sync::Mutex::new(Some(object)),
    })
}

fn attr(ino: u64, file_type: FileType, mode: u32, size: u64) -> Attr {
    Attr {
        ino,
        file_type,
        mode,
        uid: 0,
        gid: 0,
        nlink: 1,
        size,
        blocks: size.div_ceil(512),
        blksize: BLOCK,
        rdev: Default::default(),
        atime: Default::default(),
        mtime: Default::default(),
        ctime: Default::default(),
        btime: None,
        dev: None,
    }
}

struct Root;

#[async_trait(?Send)]
impl Node for Root {
    fn ino(&self) -> u64 {
        ROOT_INO
    }

    fn file_type(&self) -> FileType {
        FileType::Directory
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn getattr(&self) -> FsResult<Attr> {
        Ok(Attr {
            nlink: 2,
            ..attr(ROOT_INO, FileType::Directory, 0o711, 0)
        })
    }

    async fn setattr(&self, _: &SetAttr) -> FsResult<Attr> {
        Err(Errno::EPERM)
    }

    async fn lookup(&self, name: &[u8]) -> FsResult<Arc<dyn Node>> {
        let _ = name;
        Err(Errno::ENOENT)
    }

    async fn open(&self, _: OpenOptions) -> FsResult<Box<dyn Handle>> {
        Ok(Box::new(EmptyDir))
    }

    async fn create(&self, _: &[u8], _: &NewNode<'_>) -> FsResult<Arc<dyn Node>> {
        Err(Errno::EPERM)
    }

    async fn link(&self, _: &[u8], _: &Arc<dyn Node>) -> FsResult<()> {
        Err(Errno::EPERM)
    }

    async fn unlink(&self, _: &[u8]) -> FsResult<()> {
        Err(Errno::EPERM)
    }

    async fn rmdir(&self, _: &[u8]) -> FsResult<()> {
        Err(Errno::EPERM)
    }

    async fn rename(&self, _: &[u8], _: &Arc<dyn Node>, _: &[u8], _: RenameMode) -> FsResult<()> {
        Err(Errno::EPERM)
    }
}

struct EmptyDir;

#[async_trait(?Send)]
impl Handle for EmptyDir {
    async fn readdir(&self, _: u64, _: &mut dyn DirSink) -> FsResult<()> {
        Ok(())
    }
}

/// The node of host object `id`, which holds the object until its one open takes it; the open
/// file holds it from then on.
struct Entry {
    id: u64,
    object: std::sync::Mutex<Option<Arc<HostObject>>>,
}

#[async_trait(?Send)]
impl Node for Entry {
    fn ino(&self) -> u64 {
        self.id
    }

    fn file_type(&self) -> FileType {
        FileType::Regular
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn getattr(&self) -> FsResult<Attr> {
        let size = registry()
            .get(self.id)
            .map_or(0, |object| host_size(&object));
        Ok(attr(self.id, FileType::Regular, 0o666, size))
    }

    async fn setattr(&self, set: &SetAttr) -> FsResult<Attr> {
        if let Some(size) = set.size {
            let object = registry().get(self.id).ok_or(Errno::ENOENT)?;
            truncate(&object, size)?;
        }
        self.getattr().await
    }

    async fn open(&self, _: OpenOptions) -> FsResult<Box<dyn Handle>> {
        let object = self
            .object
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or(Errno::ENOENT)?;
        Ok(Box::new(HostHandle(object)))
    }
}

fn host_size(object: &HostObject) -> u64 {
    // SAFETY: fstat writes into the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if object.kind == Kind::File && unsafe { libc::fstat(object.raw(), &mut stat) } == 0 {
        stat.st_size as u64
    } else {
        0
    }
}

fn last_errno() -> Errno {
    Errno(
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO) as _,
    )
}

fn truncate(object: &HostObject, size: u64) -> FsResult<()> {
    // SAFETY: ftruncate on a live descriptor.
    if unsafe { libc::ftruncate(object.raw(), size as libc::off_t) } == 0 {
        Ok(())
    } else {
        Err(last_errno())
    }
}

fn result(count: isize) -> FsResult<usize> {
    if count >= 0 {
        Ok(count as usize)
    } else {
        Err(last_errno())
    }
}

/// An open host object. Sockets and streams move bytes without a position and never block the
/// supervisor here: the adapter serves their blocking calls and waits in WLK for readiness.
struct HostHandle(Arc<HostObject>);

#[async_trait(?Send)]
impl Handle for HostHandle {
    fn can_poll(&self) -> bool {
        true
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(&self.0)
    }

    fn poll(&self, table: Option<&mut PollTable<'_>>) -> PollMask {
        if let Some(table) = table {
            table.wait_on(&self.0.queue);
        }
        self.0.readiness()
    }

    async fn read_at(&self, buf: &mut [u8], offset: u64) -> FsResult<usize> {
        let object = &self.0;
        let fd = object.io_raw();
        if object.may_block() && !object.ready(libc::POLLIN | libc::POLLHUP) {
            return Err(Errno::EAGAIN);
        }
        // SAFETY: the buffer is valid for its length and the descriptor is live.
        result(unsafe {
            match object.kind {
                Kind::Socket => {
                    libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
                }
                Kind::File => libc::pread(fd, buf.as_mut_ptr().cast(), buf.len(), offset as i64),
                Kind::Stream => libc::read(fd, buf.as_mut_ptr().cast(), buf.len()),
            }
        })
    }

    async fn write_at(&self, data: &[u8], offset: u64) -> FsResult<usize> {
        let object = &self.0;
        let fd = object.io_raw();
        let mut len = data.len();
        if object.may_block() {
            if !object.ready(libc::POLLOUT) {
                return Err(Errno::EAGAIN);
            }
            len = len.min(4096);
        }
        // SAFETY: the buffer is valid for `len` bytes and the descriptor is live.
        result(unsafe {
            match object.kind {
                Kind::Socket => libc::send(
                    fd,
                    data.as_ptr().cast(),
                    len,
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                ),
                Kind::File => libc::pwrite(fd, data.as_ptr().cast(), len, offset as i64),
                Kind::Stream => libc::write(fd, data.as_ptr().cast(), len),
            }
        })
    }

    async fn set_size(&self, size: u64) -> FsResult<()> {
        truncate(&self.0, size)
    }
}
