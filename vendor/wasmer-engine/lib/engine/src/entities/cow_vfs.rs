//! Copy-on-Write Inode Virtual Filesystem Overlay, Two-Level POSIX/WASI Open-File-Description
//! Table, Deterministic Resource Quotas, and Time-Travel [`WorldStateDiff`] Inspector
//! (`CHK-21`, `CHK-06`, `SEC-18`, `CHK-25`).
//!
//! Designed for deterministic multi-branch WebAssembly execution worlds ([`WorldSlot`]):
//! - **Per-Inode Copy-on-Write (`CHK-21`):** File payloads are stored in `Arc<Vec<u8>>`-backed
//!   inodes so forking a world with active multi-file SQLite `WAL` databases (`.db`, `.db-wal`,
//!   `.db-shm`, plus open unlinked temp files) duplicates `0` file payload bytes until a branch
//!   writes to a specific inode (`Arc::make_mut`).
//! - **Two-Level POSIX/WASI Descriptor Restoration (`CHK-06`):** Separates descriptor numbers
//!   (`fd -> VfsFdEntry`) from underlying open file descriptions (`ofd_id -> VfsOpenFileDescription`),
//!   preserving `dup`/`F_DUPFD`/`renumber` shared seek offsets and `nlink == 0` unlinked-while-open
//!   anonymous inodes across `fork_cow`, `rewind`, and `.wchk`/`.wdlt` disk persistence (`ENG-08`).
//! - **Deterministic Resource Quotas (`SEC-18`):** Enforces [`VfsResourceQuota`] (`max_open_fds`,
//!   `max_overlay_bytes`, `max_single_file_bytes`, `max_overlay_entries`) prior to allocation,
//!   returning exact WASI `EMFILE` (`33`), `ENOSPC` (`51`), and `EFBIG` (`22`) errnos and
//!   reclaiming quota deterministically on `unlink`, `ftruncate` shrink, `close`, and `rewind`.
//! - **Time-Travel State Diff Inspector (`CHK-25`):** [`diff_world_slots`] compares any two
//!   [`WorldSlot`]s across `4 KiB` linear-memory pages, per-instance mutable globals, symbolic
//!   `funcref` tables, VFS files (`BLAKE3` digests), and open FD offsets/flags.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering, compiler_fence};

use wasmer_types::Pages;

use crate::{CHECKPOINT_CHUNK_SIZE, WorldSlot};

// ============================================================================
// Authoritative WASI Preview1 / WASIX v1 Errno & Flag Constants
// ============================================================================

/// WASI `ESUCCESS` (`0`).
pub const WASI_ESUCCESS: i32 = 0;
/// WASI `EACCES` (`2`): permission denied.
pub const WASI_EACCES: i32 = 2;
/// WASI `EBADF` (`8`): bad file descriptor or incompatible open mode.
pub const WASI_EBADF: i32 = 8;
/// WASI `EEXIST` (`20`): file or directory already exists.
pub const WASI_EEXIST: i32 = 20;
/// WASI `EFBIG` (`22`): file exceeds [`VfsResourceQuota::max_single_file_bytes`].
pub const WASI_EFBIG: i32 = 22;
/// WASI `EINVAL` (`28`): invalid argument or negative seek offset.
pub const WASI_EINVAL: i32 = 28;
/// WASI `EIO` (`29`): I/O error.
pub const WASI_EIO: i32 = 29;
/// WASI `EISDIR` (`31`): illegal file operation on a directory.
pub const WASI_EISDIR: i32 = 31;
/// WASI `ELOOP` (`32`): symbolic link loop limit exceeded.
pub const WASI_ELOOP: i32 = 32;
/// WASI `EMFILE` (`33`): open descriptor count reached [`VfsResourceQuota::max_open_fds`].
pub const WASI_EMFILE: i32 = 33;
/// WASI `ENAMETOOLONG` (`37`): path exceeds `4096` bytes.
pub const WASI_ENAMETOOLONG: i32 = 37;
/// WASI `ENOENT` (`44`): no such file or directory.
pub const WASI_ENOENT: i32 = 44;
/// WASI `ENOEXEC` (`45`): invalid executable / dynamic-library handle.
pub const WASI_ENOEXEC: i32 = 45;
/// WASI `ENOSPC` (`51`): VFS overlay exceeded [`VfsResourceQuota::max_overlay_bytes`] or `max_overlay_entries`.
pub const WASI_ENOSPC: i32 = 51;
/// WASI `ENOSYS` (`52`): unsupported syscall.
pub const WASI_ENOSYS: i32 = 52;
/// WASI `ENOTDIR` (`54`): not a directory.
pub const WASI_ENOTDIR: i32 = 54;
/// WASI `ENOTEMPTY` (`55`): directory not empty.
pub const WASI_ENOTEMPTY: i32 = 55;
/// WASI `EOVERFLOW` (`61`): value too large for data type.
pub const WASI_EOVERFLOW: i32 = 61;
/// WASI `EPERM` (`63`): operation not permitted.
pub const WASI_EPERM: i32 = 63;
/// WASI `ERANGE` (`68`): result buffer too small.
pub const WASI_ERANGE: i32 = 68;
/// WASI `ESPIPE` (`70`): illegal seek on pipe/stdio stream.
pub const WASI_ESPIPE: i32 = 70;

/// WASI `filetype`: character device (`2`, used for stdio FDs `0..=2`).
pub const WASI_FILETYPE_CHARACTER_DEVICE: u8 = 2;
/// WASI `filetype`: directory (`3`).
pub const WASI_FILETYPE_DIRECTORY: u8 = 3;
/// WASI `filetype`: regular file (`4`).
pub const WASI_FILETYPE_REGULAR_FILE: u8 = 4;
/// WASI `filetype`: symbolic link (`7`).
pub const WASI_FILETYPE_SYMBOLIC_LINK: u8 = 7;

/// WASI `oflags`: create file if it does not exist (`1 << 0`).
pub const WASI_OFLAGS_CREAT: u16 = 1 << 0;
/// WASI `oflags`: fail if not a directory (`1 << 1`).
pub const WASI_OFLAGS_DIRECTORY: u16 = 1 << 1;
/// WASI `oflags`: fail if file already exists (`1 << 2`).
pub const WASI_OFLAGS_EXCL: u16 = 1 << 2;
/// WASI `oflags`: truncate existing regular file to length `0` (`1 << 3`).
pub const WASI_OFLAGS_TRUNC: u16 = 1 << 3;

/// WASI `fdflags`: append all sequential `fd_write`s to end-of-file (`1 << 0`).
pub const WASI_FDFLAGS_APPEND: u16 = 1 << 0;
/// WASI `fdflags`: synchronized data integrity (`1 << 1`).
pub const WASI_FDFLAGS_DSYNC: u16 = 1 << 1;
/// WASI `fdflags`: non-blocking mode (`1 << 2`).
pub const WASI_FDFLAGS_NONBLOCK: u16 = 1 << 2;
/// WASI `fdflags`: synchronized read (`1 << 3`).
pub const WASI_FDFLAGS_RSYNC: u16 = 1 << 3;
/// WASI `fdflags`: synchronized file integrity (`1 << 4`).
pub const WASI_FDFLAGS_SYNC: u16 = 1 << 4;

/// WASI `rights`: `FD_READ` (`1 << 1`).
pub const WASI_RIGHTS_FD_READ: u64 = 1 << 1;
/// WASI `rights`: `FD_WRITE` (`1 << 6`).
pub const WASI_RIGHTS_FD_WRITE: u64 = 1 << 6;
/// WASI `rights`: `FD_READDIR` (`1 << 14`).
pub const WASI_RIGHTS_FD_READDIR: u64 = 1 << 14;

const COW_VFS_WIRE_MAGIC: [u8; 8] = *b"COWVFS01";
const MAX_VFS_PATH_BYTES: usize = 4096;
const MAX_SYMLINK_HOPS: usize = 16;

// ============================================================================
// Shared Immutable Base Layer & Deterministic Per-World Quotas
// ============================================================================

/// Immutable read-only base filesystem tree shared zero-copy across thousands of
/// [`CowOverlayVfs`] instances (`0` bytes charged against per-world [`VfsResourceQuota`]).
#[derive(Clone, Debug, Default)]
pub struct VfsBaseLayer {
    /// Immutable base regular files keyed by normalized absolute path (`"/..."`).
    pub files: BTreeMap<String, Arc<Vec<u8>>>,
    /// Immutable base directories keyed by normalized absolute path (`"/"`, `"/world"`, ...).
    pub dirs: BTreeSet<String>,
}

impl VfsBaseLayer {
    /// Creates a minimal empty base filesystem containing `"/"`, `"/world"`, and `"/tmp"`.
    pub fn empty() -> Arc<Self> {
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_string());
        dirs.insert("/world".to_string());
        dirs.insert("/tmp".to_string());
        Arc::new(Self {
            files: BTreeMap::new(),
            dirs,
        })
    }

    /// Loads `host_root` into `"/"` alongside optional in-memory `extra_files`.
    pub fn load_from_host_dir(host_root: &Path, extra_files: &[(&str, Vec<u8>)]) -> Arc<Self> {
        Self::load_from_host_dir_with_mounts(host_root, &[], extra_files)
    }

    /// Loads `host_root` into `"/"`, mounts each `(mount_prefix, host_dir)` subtree, and inserts
    /// `extra_files`.
    pub fn load_from_host_dir_with_mounts(
        host_root: &Path,
        extra_mounts: &[(&str, &Path)],
        extra_files: &[(&str, Vec<u8>)],
    ) -> Arc<Self> {
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_string());
        dirs.insert("/world".to_string());
        dirs.insert("/tmp".to_string());

        fn walk(
            cur: &Path,
            base: &Path,
            mount_prefix: &str,
            files: &mut BTreeMap<String, Arc<Vec<u8>>>,
            dirs: &mut BTreeSet<String>,
        ) {
            let Ok(rd) = fs::read_dir(cur) else { return };
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(rel) = p.strip_prefix(base) else {
                    continue;
                };
                let rel_s = rel.to_string_lossy().replace('\\', "/");
                let vpath = if mount_prefix == "/" {
                    format!("/{rel_s}")
                } else {
                    format!("{mount_prefix}/{rel_s}")
                };
                let mut anc = Path::new(&vpath);
                while let Some(par) = anc.parent() {
                    let s = par.to_string_lossy().to_string();
                    if s.is_empty() {
                        break;
                    }
                    dirs.insert(s);
                    anc = par;
                }
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        dirs.insert(vpath);
                        walk(&p, base, mount_prefix, files, dirs);
                    } else if ft.is_file()
                        && let Ok(bytes) = fs::read(&p)
                    {
                        files.insert(vpath, Arc::new(bytes));
                    }
                }
            }
        }

        walk(host_root, host_root, "/", &mut files, &mut dirs);
        for &(mp, hdir) in extra_mounts {
            dirs.insert(mp.to_string());
            walk(hdir, hdir, mp, &mut files, &mut dirs);
        }
        for (vp, data) in extra_files {
            let vpath = (*vp).to_string();
            let mut anc = Path::new(&vpath);
            while let Some(par) = anc.parent() {
                let s = par.to_string_lossy().to_string();
                if s.is_empty() {
                    break;
                }
                dirs.insert(s);
                anc = par;
            }
            files.insert(vpath, Arc::new(data.clone()));
        }
        Arc::new(Self { files, dirs })
    }
}

/// Deterministic per-world VFS and file-descriptor resource budget (`SEC-18`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsResourceQuota {
    /// Maximum simultaneously open descriptors in the world's FD table (including `0..=3`).
    /// Exceeding this limit returns [`WASI_EMFILE`] (`33`).
    pub max_open_fds: usize,
    /// Maximum total bytes across all dirty/created overlay regular-file inodes (including
    /// unlinked-while-open anonymous inodes). Exceeding this limit returns [`WASI_ENOSPC`] (`51`).
    pub max_overlay_bytes: u64,
    /// Maximum byte length of any single overlay file. Exceeding this limit returns
    /// [`WASI_EFBIG`] (`22`).
    pub max_single_file_bytes: u64,
    /// Maximum total overlay namespace entries plus anonymous open inodes. Exceeding this limit
    /// returns [`WASI_ENOSPC`] (`51`).
    pub max_overlay_entries: usize,
}

impl Default for VfsResourceQuota {
    fn default() -> Self {
        Self {
            max_open_fds: 1_024,
            max_overlay_bytes: 256 * 1024 * 1024,
            max_single_file_bytes: 128 * 1024 * 1024,
            max_overlay_entries: 16_384,
        }
    }
}

impl VfsResourceQuota {
    /// Constructs a default [`VfsResourceQuota`] (`1,024` FDs, `256 MiB` total overlay,
    /// `128 MiB` max single file, `16,384` overlay entries).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder setting `max_open_fds`.
    pub fn with_max_open_fds(mut self, max_open_fds: usize) -> Self {
        self.max_open_fds = max_open_fds;
        self
    }

    /// Builder setting `max_overlay_bytes`.
    pub fn with_max_overlay_bytes(mut self, max_overlay_bytes: u64) -> Self {
        self.max_overlay_bytes = max_overlay_bytes;
        self
    }

    /// Builder setting `max_single_file_bytes`.
    pub fn with_max_single_file_bytes(mut self, max_single_file_bytes: u64) -> Self {
        self.max_single_file_bytes = max_single_file_bytes;
        self
    }

    /// Builder setting `max_overlay_entries`.
    pub fn with_max_overlay_entries(mut self, max_overlay_entries: usize) -> Self {
        self.max_overlay_entries = max_overlay_entries;
        self
    }
}

/// Access mode recorded on an open file description (`O_RDONLY`, `O_WRONLY`, `O_RDWR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsAccessMode {
    /// Read-only access (`O_RDONLY`).
    ReadOnly,
    /// Write-only access (`O_WRONLY`).
    WriteOnly,
    /// Read and write access (`O_RDWR`).
    ReadWrite,
}

impl VfsAccessMode {
    /// Returns `true` when reads (`fd_read` / `fd_pread`) are permitted.
    pub fn can_read(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadWrite)
    }

    /// Returns `true` when writes (`fd_write` / `fd_pwrite` / `ftruncate`) are permitted.
    pub fn can_write(self) -> bool {
        matches!(self, Self::WriteOnly | Self::ReadWrite)
    }

    fn to_tag(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::WriteOnly => 1,
            Self::ReadWrite => 2,
        }
    }

    fn from_tag(t: u8) -> Result<Self, String> {
        match t {
            0 => Ok(Self::ReadOnly),
            1 => Ok(Self::WriteOnly),
            2 => Ok(Self::ReadWrite),
            other => Err(format!("invalid VfsAccessMode tag {other}")),
        }
    }
}

/// Per-world POSIX advisory lock state held on an open file description (`CHK-21`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VfsAdvisoryLock {
    /// No advisory lock held.
    #[default]
    Unlocked,
    /// Shared read lock (`F_RDLCK` / `LOCK_SH`).
    Shared,
    /// Exclusive write lock (`F_WRLCK` / `LOCK_EX`).
    Exclusive,
}

impl VfsAdvisoryLock {
    fn to_tag(self) -> u8 {
        match self {
            Self::Unlocked => 0,
            Self::Shared => 1,
            Self::Exclusive => 2,
        }
    }

    fn from_tag(t: u8) -> Result<Self, String> {
        match t {
            0 => Ok(Self::Unlocked),
            1 => Ok(Self::Shared),
            2 => Ok(Self::Exclusive),
            other => Err(format!("invalid VfsAdvisoryLock tag {other}")),
        }
    }
}

/// File metadata snapshot returned by [`CowOverlayVfs::fd_filestat_get`] and
/// [`CowOverlayVfs::path_filestat_get`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsStat {
    /// Stable 64-bit inode identifier.
    pub ino: u64,
    /// WASI `filetype` tag (`WASI_FILETYPE_*`).
    pub filetype: u8,
    /// Hard-link count (`0` for unlinked-while-open anonymous files).
    pub nlink: u64,
    /// Logical byte size (`0` for directories).
    pub size: u64,
    /// Modification timestamp in nanoseconds.
    pub mtime_ns: u64,
}

// ============================================================================
// Internal Inode, Namespace, and Two-Level POSIX FD Structures
// ============================================================================

#[derive(Clone, Debug)]
enum VfsNamespaceEntry {
    File(u64),
    Dir {
        ino: u64,
        mtime_ns: u64,
    },
    Symlink {
        ino: u64,
        target: String,
        mtime_ns: u64,
    },
    Tombstone,
}

#[derive(Clone, Debug)]
struct VfsFileInode {
    ino: u64,
    data: Arc<Vec<u8>>,
    nlink: u32,
    open_refcount: u32,
    dirty_overlay: bool,
    mtime_ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OpenFileTarget {
    Stdio(u8), // 0 = stdin, 1 = stdout, 2 = stderr
    Directory {
        path: String,
        ino: u64,
    },
    RegularFile {
        inode_id: u64,
        opened_path: String,
    },
}

#[derive(Clone, Debug)]
struct VfsOpenFileDescription {
    id: u64,
    target: OpenFileTarget,
    access_mode: VfsAccessMode,
    status_flags: u16,
    offset: u64,
    advisory_lock: VfsAdvisoryLock,
    fd_refcount: u32,
}

static TOTAL_ZDR_SCRUBBED_VFS_BYTES: AtomicU64 = AtomicU64::new(0);

fn scrub_slice_safe(buf: &mut [u8]) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let len = buf.len();
    buf.fill(0);
    std::hint::black_box(buf as &mut [u8]);
    compiler_fence(Ordering::SeqCst);
    TOTAL_ZDR_SCRUBBED_VFS_BYTES.fetch_add(
        u64::try_from(len).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    len
}

#[derive(Clone, Copy, Debug)]
struct VfsFdEntry {
    ofd_id: u64,
    cloexec: bool,
    ephemeral: bool,
    rights_base: u64,
    rights_inheriting: u64,
}

/// Snapshot view of one open guest descriptor for inspection and diffing (`CHK-06` / `CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VfsOpenFdSnapshot {
    /// Guest file descriptor number.
    pub fd: i32,
    /// Underlying POSIX open-file-description identifier (shared across `dup`ed FDs).
    pub open_file_description_id: u64,
    /// Logical path at open time (or `"<unlinked:path>"` when `nlink == 0`).
    pub path: String,
    /// Whether this descriptor refers to a directory.
    pub is_dir: bool,
    /// Whether the underlying regular file has been unlinked (`nlink == 0`) while still open.
    pub is_unlinked: bool,
    /// Current shared byte offset.
    pub offset: u64,
    /// WASI `fdflags` bitmask (`APPEND`, `NONBLOCK`, `SYNC`, ...).
    pub status_flags: u16,
    /// Access mode (`ReadOnly`, `WriteOnly`, `ReadWrite`).
    pub access_mode: VfsAccessMode,
    /// Per-world advisory lock state.
    pub advisory_lock: VfsAdvisoryLock,
}

// ============================================================================
// CowOverlayVfs Implementation
// ============================================================================

/// Per-world Copy-on-Write inode virtual filesystem overlay with two-level POSIX open-file
/// descriptions and deterministic [`VfsResourceQuota`] enforcement (`CHK-21`, `CHK-06`, `SEC-18`).
#[derive(Clone, Debug)]
pub struct CowOverlayVfs {
    base: Arc<VfsBaseLayer>,
    quota: VfsResourceQuota,
    overlay_bytes_used: u64,
    next_ino: u64,
    next_ofd_id: u64,
    entries: BTreeMap<String, VfsNamespaceEntry>,
    inodes: BTreeMap<u64, VfsFileInode>,
    open_files: BTreeMap<u64, VfsOpenFileDescription>,
    fds: BTreeMap<i32, VfsFdEntry>,
    /// Captured guest `stdout` bytes written to FD `1` (or `dup`s of FD `1`).
    pub stdout_buf: Vec<u8>,
    /// Captured guest `stderr` bytes written to FD `2` (or `dup`s of FD `2`).
    pub stderr_buf: Vec<u8>,
    /// When `true` (`SEC-23` Zero-Data-Retention mode), uniquely owned file and stdio buffers are
    /// scrubbed to `0x00` with non-elidable memory barriers upon truncation, unlink GC, or `Drop`.
    zero_on_drop: bool,
}

impl Drop for CowOverlayVfs {
    fn drop(&mut self) {
        if self.zero_on_drop {
            let _ = self.scrub_uniquely_owned_buffers();
        }
    }
}

impl CowOverlayVfs {
    /// Creates a new [`CowOverlayVfs`] over `base` with [`VfsResourceQuota::default()`] and
    /// standard descriptors `0` (`stdin`), `1` (`stdout`), `2` (`stderr`), and `3` (`"/"` preopen).
    pub fn new(base: Arc<VfsBaseLayer>) -> Self {
        Self::with_quota(base, VfsResourceQuota::default())
    }

    /// Creates a new [`CowOverlayVfs`] over `base` enforcing `quota`.
    pub fn with_quota(base: Arc<VfsBaseLayer>, quota: VfsResourceQuota) -> Self {
        let mut open_files = BTreeMap::new();
        let mut fds = BTreeMap::new();

        for (fd_num, sid, mode) in [
            (0i32, 0u8, VfsAccessMode::ReadOnly),
            (1i32, 1u8, VfsAccessMode::WriteOnly),
            (2i32, 2u8, VfsAccessMode::WriteOnly),
        ] {
            let ofd_id = u64::from(sid) + 1;
            open_files.insert(
                ofd_id,
                VfsOpenFileDescription {
                    id: ofd_id,
                    target: OpenFileTarget::Stdio(sid),
                    access_mode: mode,
                    status_flags: 0,
                    offset: 0,
                    advisory_lock: VfsAdvisoryLock::Unlocked,
                    fd_refcount: 1,
                },
            );
            fds.insert(
                fd_num,
                VfsFdEntry {
                    ofd_id,
                    cloexec: false,
                    ephemeral: false,
                    rights_base: u64::MAX,
                    rights_inheriting: u64::MAX,
                },
            );
        }

        // FD 3: preopened root directory `"/"`
        open_files.insert(
            4,
            VfsOpenFileDescription {
                id: 4,
                target: OpenFileTarget::Directory {
                    path: "/".to_string(),
                    ino: Self::deterministic_base_ino("/"),
                },
                access_mode: VfsAccessMode::ReadOnly,
                status_flags: 0,
                offset: 0,
                advisory_lock: VfsAdvisoryLock::Unlocked,
                fd_refcount: 1,
            },
        );
        fds.insert(
            3,
            VfsFdEntry {
                ofd_id: 4,
                cloexec: false,
                ephemeral: false,
                rights_base: u64::MAX,
                rights_inheriting: u64::MAX,
            },
        );

        Self {
            base,
            quota,
            overlay_bytes_used: 0,
            next_ino: 1_000_000,
            next_ofd_id: 5,
            entries: BTreeMap::new(),
            inodes: BTreeMap::new(),
            open_files,
            fds,
            stdout_buf: Vec::with_capacity(1024),
            stderr_buf: Vec::with_capacity(256),
            zero_on_drop: false,
        }
    }

    /// Deterministic FNV-1a 64-bit non-zero inode hash for immutable base paths.
    pub fn deterministic_base_ino(path: &str) -> u64 {
        let mut h: u64 = 14_695_981_039_346_656_037;
        for &b in path.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(1_099_511_628_211);
        }
        (h & 0x7FFF_FFFF_FFFF_FFFF) | 1
    }

    /// Normalizes `raw` relative to `base_dir` into a canonical `"/"`-prefixed virtual path.
    pub fn normalize_path(base_dir: &str, raw: &str) -> String {
        let joined = if raw.starts_with('/') {
            raw.to_string()
        } else if base_dir == "/" {
            format!("/{raw}")
        } else {
            format!("{base_dir}/{raw}")
        };
        let mut parts: Vec<&str> = Vec::new();
        for seg in joined.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            } else if seg == ".." {
                parts.pop();
            } else {
                parts.push(seg);
            }
        }
        if parts.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", parts.join("/"))
        }
    }

    /// Shared immutable base filesystem layer.
    pub fn base(&self) -> &Arc<VfsBaseLayer> {
        &self.base
    }

    /// Active [`VfsResourceQuota`] enforced on this VFS.
    pub fn quota(&self) -> VfsResourceQuota {
        self.quota
    }

    /// Updates the [`VfsResourceQuota`] enforced on subsequent allocations/opens.
    pub fn set_quota(&mut self, quota: VfsResourceQuota) {
        self.quota = quota;
    }

    /// Enables or disables `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode on this VFS overlay.
    pub fn set_zero_on_drop(&mut self, enabled: bool) {
        self.zero_on_drop = enabled;
    }

    /// Returns `true` when `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode is active.
    pub fn zero_on_drop(&self) -> bool {
        self.zero_on_drop
    }

    /// Deterministically zeroes all uniquely owned (`Arc::strong_count == 1`) overlay file buffers
    /// plus `stdout_buf` and `stderr_buf` using non-elidable barriers (`SEC-23`), returning total
    /// scrubbed bytes.
    pub fn scrub_uniquely_owned_buffers(&mut self) -> usize {
        let mut total = 0usize;
        for inode in self.inodes.values_mut() {
            if inode.dirty_overlay
                && let Some(vec_mut) = Arc::get_mut(&mut inode.data)
            {
                total += scrub_slice_safe(vec_mut);
            }
        }
        total += scrub_slice_safe(&mut self.stdout_buf);
        total += scrub_slice_safe(&mut self.stderr_buf);
        total
    }

    /// Cumulative VFS file and stdio bytes scrubbed across the process in `SEC-23`
    /// Zero-Data-Retention mode.
    pub fn total_zdr_scrubbed_bytes() -> u64 {
        TOTAL_ZDR_SCRUBBED_VFS_BYTES.load(Ordering::Relaxed)
    }

    /// Marks or unmarks `fd` (`>= 4`) as an ephemeral external/socket/lease descriptor (`CHK-26`)
    /// that should be closed automatically when applying a restore sanitization policy.
    pub fn mark_fd_ephemeral(&mut self, fd: i32, ephemeral: bool) -> Result<(), i32> {
        if (0..=3).contains(&fd) {
            return Err(WASI_EINVAL);
        }
        let Some(fde) = self.fds.get_mut(&fd) else {
            return Err(WASI_EBADF);
        };
        fde.ephemeral = ephemeral;
        Ok(())
    }

    /// Returns `true` if `fd` is currently flagged as an ephemeral descriptor (`CHK-26`).
    pub fn fd_is_ephemeral(&self, fd: i32) -> Result<bool, i32> {
        self.fds.get(&fd).map(|e| e.ephemeral).ok_or(WASI_EBADF)
    }

    /// Closes all open guest descriptors (`>= 4`) flagged `ephemeral` (`CHK-26`), returning the
    /// number of closed descriptors.
    pub fn close_ephemeral_fds(&mut self) -> usize {
        let targets: Vec<i32> = self
            .fds
            .iter()
            .filter_map(|(&fd, fde)| (fd >= 4 && fde.ephemeral).then_some(fd))
            .collect();
        let mut closed = 0usize;
        for fd in targets {
            if self.fd_close(fd).is_ok() {
                closed += 1;
            }
        }
        closed
    }

    /// Unlinks, tombstones, closes any open descriptors to, and scrubs uniquely owned payloads of
    /// every visible regular file or symlink whose normalized path matches `should_scrub`
    /// (`CHK-26` / `SEC-23`), returning the count of scrubbed files.
    pub fn scrub_paths_matching(&mut self, mut should_scrub: impl FnMut(&str) -> bool) -> usize {
        let mut candidate_paths: BTreeSet<String> = BTreeSet::new();
        for f in self.base.files.keys() {
            if !matches!(self.entries.get(f), Some(VfsNamespaceEntry::Tombstone))
                && should_scrub(f)
            {
                candidate_paths.insert(f.clone());
            }
        }
        for (p, e) in &self.entries {
            if matches!(
                e,
                VfsNamespaceEntry::File(_) | VfsNamespaceEntry::Symlink { .. }
            ) && should_scrub(p)
            {
                candidate_paths.insert(p.clone());
            }
        }
        // Also inspect open regular-file descriptors whose opened_path matches `should_scrub`
        // (even if already unlinked prior to sanitization!).
        let mut target_inodes: BTreeSet<u64> = BTreeSet::new();
        for p in &candidate_paths {
            if let Some(VfsNamespaceEntry::File(ino)) = self.entries.get(p) {
                target_inodes.insert(*ino);
            }
        }
        for ofd in self.open_files.values() {
            if let OpenFileTarget::RegularFile {
                inode_id,
                opened_path,
            } = &ofd.target
                && should_scrub(opened_path)
            {
                target_inodes.insert(*inode_id);
            }
        }

        // Close any open FDs pointing to scrubbed secret inodes first.
        if !target_inodes.is_empty() {
            let fds_to_close: Vec<i32> = self
                .fds
                .iter()
                .filter_map(|(&fd, fde)| {
                    if fd < 4 {
                        return None;
                    }
                    let ofd = self.open_files.get(&fde.ofd_id)?;
                    match &ofd.target {
                        OpenFileTarget::RegularFile { inode_id, .. }
                            if target_inodes.contains(inode_id) =>
                        {
                            Some(fd)
                        }
                        _ => None,
                    }
                })
                .collect();
            for fd in fds_to_close {
                let _ = self.fd_close(fd);
            }
        }

        // Scrub any uniquely owned secret inode payload buffers before unlinking.
        for &ino in &target_inodes {
            if let Some(inode) = self.inodes.get_mut(&ino) {
                if inode.dirty_overlay {
                    let old_len = u64::try_from(inode.data.len()).unwrap_or(0);
                    self.overlay_bytes_used = self.overlay_bytes_used.saturating_sub(old_len);
                    inode.dirty_overlay = false;
                }
                if let Some(vec_mut) = Arc::get_mut(&mut inode.data) {
                    let _ = scrub_slice_safe(vec_mut);
                }
                inode.data = Arc::new(Vec::new());
            }
        }

        let mut scrubbed = 0usize;
        for path in &candidate_paths {
            if self.path_unlink_file(3, path).is_ok() {
                scrubbed += 1;
            }
        }
        // Count any already-unlinked secret anonymous inodes whose open FDs we just purged.
        let extra_anon = target_inodes.len().saturating_sub(scrubbed);
        scrubbed + extra_anon
    }

    /// Currently accounted dirty/created overlay file bytes (including unlinked-while-open inodes).
    pub fn overlay_bytes_used(&self) -> u64 {
        self.overlay_bytes_used
    }

    /// Recomputes dirty overlay byte usage directly from the inode table (for invariant audits).
    pub fn recompute_overlay_bytes(&self) -> u64 {
        self.inodes
            .values()
            .filter(|ino| ino.dirty_overlay)
            .map(|ino| u64::try_from(ino.data.len()).unwrap_or(u64::MAX))
            .sum()
    }

    /// Number of currently open guest file descriptors (including `0..=3`).
    pub fn open_fd_count(&self) -> usize {
        self.fds.len()
    }

    /// Number of currently live `nlink == 0` unlinked-while-open anonymous regular-file inodes.
    pub fn anonymous_inode_count(&self) -> usize {
        self.inodes.values().filter(|i| i.nlink == 0).count()
    }

    /// Number of active overlay namespace entries plus anonymous open inodes.
    pub fn overlay_entry_count(&self) -> usize {
        self.entries.len() + self.anonymous_inode_count()
    }

    /// Returns snapshots of all open guest file descriptors sorted by descriptor number.
    pub fn open_fds_snapshot(&self) -> Vec<VfsOpenFdSnapshot> {
        let mut out = Vec::with_capacity(self.fds.len());
        for (&fd, entry) in &self.fds {
            let Some(ofd) = self.open_files.get(&entry.ofd_id) else {
                continue;
            };
            let (path, is_dir, is_unlinked) = match &ofd.target {
                OpenFileTarget::Stdio(0) => ("/dev/stdin".to_string(), false, false),
                OpenFileTarget::Stdio(1) => ("/dev/stdout".to_string(), false, false),
                OpenFileTarget::Stdio(_) => ("/dev/stderr".to_string(), false, false),
                OpenFileTarget::Directory { path, .. } => (path.clone(), true, false),
                OpenFileTarget::RegularFile {
                    inode_id,
                    opened_path,
                } => {
                    let unlinked = self
                        .inodes
                        .get(inode_id)
                        .is_none_or(|inode| inode.nlink == 0);
                    (opened_path.clone(), false, unlinked)
                }
            };
            out.push(VfsOpenFdSnapshot {
                fd,
                open_file_description_id: ofd.id,
                path,
                is_dir,
                is_unlinked,
                offset: ofd.offset,
                status_flags: ofd.status_flags,
                access_mode: ofd.access_mode,
                advisory_lock: ofd.advisory_lock,
            });
        }
        out
    }

    /// Returns `true` if `path` currently resolves to an existing directory.
    pub fn is_dir(&self, path: &str) -> bool {
        let Ok(resolved) = self.resolve_symlinks(path, true) else {
            return false;
        };
        match self.entries.get(&resolved) {
            Some(VfsNamespaceEntry::Dir { .. }) => true,
            Some(
                VfsNamespaceEntry::File(_)
                | VfsNamespaceEntry::Symlink { .. }
                | VfsNamespaceEntry::Tombstone,
            ) => false,
            None => self.base.dirs.contains(&resolved),
        }
    }

    /// Returns the shared `Arc<Vec<u8>>` contents of `path` if it resolves to an existing regular file.
    pub fn get_file(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        let resolved = self.resolve_symlinks(path, true).ok()?;
        match self.entries.get(&resolved) {
            Some(VfsNamespaceEntry::File(ino)) => {
                self.inodes.get(ino).map(|inode| Arc::clone(&inode.data))
            }
            Some(
                VfsNamespaceEntry::Dir { .. }
                | VfsNamespaceEntry::Symlink { .. }
                | VfsNamespaceEntry::Tombstone,
            ) => None,
            None => self.base.files.get(&resolved).cloned(),
        }
    }

    // ------------------------------------------------------------------------
    // Internal Resolution, Quota & GC Helpers
    // ------------------------------------------------------------------------

    fn alloc_ino(&mut self) -> u64 {
        let id = self.next_ino;
        self.next_ino += 1;
        id
    }

    fn alloc_ofd_id(&mut self) -> u64 {
        let id = self.next_ofd_id;
        self.next_ofd_id += 1;
        id
    }

    fn alloc_lowest_free_fd(&self, min_fd: i32) -> Result<i32, i32> {
        if min_fd < 0 {
            return Err(WASI_EINVAL);
        }
        if self.fds.len() >= self.quota.max_open_fds {
            return Err(WASI_EMFILE);
        }
        let mut cand = min_fd;
        while self.fds.contains_key(&cand) {
            cand = cand.checked_add(1).ok_or(WASI_EMFILE)?;
        }
        Ok(cand)
    }

    fn dir_path_from_dirfd(&self, dirfd: i32) -> Result<String, i32> {
        let Some(fde) = self.fds.get(&dirfd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        match &ofd.target {
            OpenFileTarget::Directory { path, .. } => Ok(path.clone()),
            _ => Err(WASI_ENOTDIR),
        }
    }

    fn resolve_dirfd_and_raw(&self, dirfd: i32, raw: &str) -> Result<String, i32> {
        if raw.is_empty() {
            return Err(WASI_ENOENT);
        }
        if raw.len() > MAX_VFS_PATH_BYTES || raw.as_bytes().contains(&0) {
            return Err(WASI_ENAMETOOLONG);
        }
        let base_dir = if raw.starts_with('/') {
            "/".to_string()
        } else {
            self.dir_path_from_dirfd(dirfd)?
        };
        Ok(Self::normalize_path(&base_dir, raw))
    }

    fn resolve_symlinks(&self, norm_path: &str, follow_final: bool) -> Result<String, i32> {
        let mut cur = norm_path.to_string();
        for _ in 0..MAX_SYMLINK_HOPS {
            let segs: Vec<&str> = cur.split('/').filter(|s| !s.is_empty()).collect();
            let mut prefix = String::new();
            let mut redirected: Option<String> = None;
            for (i, seg) in segs.iter().enumerate() {
                prefix.push('/');
                prefix.push_str(seg);
                let is_last = i + 1 == segs.len();
                if is_last && !follow_final {
                    break;
                }
                if let Some(VfsNamespaceEntry::Symlink { target, .. }) = self.entries.get(&prefix) {
                    let parent = Path::new(&prefix)
                        .parent()
                        .map(|p| {
                            let s = p.to_string_lossy().to_string();
                            if s.is_empty() { "/".to_string() } else { s }
                        })
                        .unwrap_or_else(|| "/".to_string());
                    let mut next = Self::normalize_path(&parent, target);
                    for tail in &segs[i + 1..] {
                        if next == "/" {
                            next = format!("/{tail}");
                        } else {
                            next.push('/');
                            next.push_str(tail);
                        }
                    }
                    redirected = Some(next);
                    break;
                }
            }
            if let Some(next_p) = redirected {
                cur = next_p;
            } else {
                return Ok(cur);
            }
        }
        Err(WASI_ELOOP)
    }

    fn parent_exists_as_dir(&self, norm_path: &str) -> bool {
        if norm_path == "/" {
            return true;
        }
        let par = Path::new(norm_path)
            .parent()
            .map(|p| {
                let s = p.to_string_lossy().to_string();
                if s.is_empty() { "/".to_string() } else { s }
            })
            .unwrap_or_else(|| "/".to_string());
        self.is_dir(&par)
    }

    fn base_has_any(&self, norm_path: &str) -> bool {
        self.base.files.contains_key(norm_path) || self.base.dirs.contains(norm_path)
    }

    fn ensure_base_file_materialized(&mut self, norm_path: &str, now_ns: u64) -> Option<u64> {
        if let Some(VfsNamespaceEntry::File(ino)) = self.entries.get(norm_path) {
            return Some(*ino);
        }
        if self.entries.contains_key(norm_path) {
            return None;
        }
        let base_bytes = self.base.files.get(norm_path).cloned()?;
        let ino = self.alloc_ino();
        self.inodes.insert(
            ino,
            VfsFileInode {
                ino,
                data: base_bytes,
                nlink: 1,
                open_refcount: 0,
                dirty_overlay: false,
                mtime_ns: now_ns,
            },
        );
        self.entries
            .insert(norm_path.to_string(), VfsNamespaceEntry::File(ino));
        Some(ino)
    }

    fn gc_inode_if_dead(&mut self, ino: u64) {
        let should_remove = self
            .inodes
            .get(&ino)
            .is_some_and(|inode| inode.nlink == 0 && inode.open_refcount == 0);
        if should_remove && let Some(mut removed) = self.inodes.remove(&ino) {
            if removed.dirty_overlay {
                let len_u64 = u64::try_from(removed.data.len()).unwrap_or(0);
                self.overlay_bytes_used = self.overlay_bytes_used.saturating_sub(len_u64);
            }
            if self.zero_on_drop
                && let Some(vec_mut) = Arc::get_mut(&mut removed.data)
            {
                let _ = scrub_slice_safe(vec_mut);
            }
        }
    }

    fn release_fd_entry(&mut self, entry: VfsFdEntry) {
        let mut closed_file_ino: Option<u64> = None;
        if let Some(ofd) = self.open_files.get_mut(&entry.ofd_id) {
            ofd.fd_refcount = ofd.fd_refcount.saturating_sub(1);
            if ofd.fd_refcount == 0 {
                if let OpenFileTarget::RegularFile { inode_id, .. } = ofd.target {
                    closed_file_ino = Some(inode_id);
                }
                self.open_files.remove(&entry.ofd_id);
            }
        }
        if let Some(ino) = closed_file_ino {
            if let Some(inode) = self.inodes.get_mut(&ino) {
                inode.open_refcount = inode.open_refcount.saturating_sub(1);
            }
            self.gc_inode_if_dead(ino);
        }
    }

    fn check_new_overlay_entry_quota(&self, target_path: &str) -> Result<(), i32> {
        let already_in_entries = self.entries.contains_key(target_path);
        if !already_in_entries && self.overlay_entry_count() + 1 > self.quota.max_overlay_entries {
            return Err(WASI_ENOSPC);
        }
        Ok(())
    }

    // ------------------------------------------------------------------------
    // Public WASI / POSIX Operations
    // ------------------------------------------------------------------------

    /// Queries [`VfsStat`] metadata for `raw_path` relative to `dirfd`.
    pub fn path_filestat_get(
        &self,
        dirfd: i32,
        raw_path: &str,
        follow_symlinks: bool,
        now_ns: u64,
    ) -> Result<(String, VfsStat), i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, raw_path)?;
        let vp = self.resolve_symlinks(&norm, follow_symlinks)?;
        match self.entries.get(&vp) {
            Some(VfsNamespaceEntry::File(ino)) => {
                let inode = self.inodes.get(ino).ok_or(WASI_ENOENT)?;
                Ok((
                    vp,
                    VfsStat {
                        ino: inode.ino,
                        filetype: WASI_FILETYPE_REGULAR_FILE,
                        nlink: u64::from(inode.nlink),
                        size: u64::try_from(inode.data.len()).unwrap_or(u64::MAX),
                        mtime_ns: inode.mtime_ns,
                    },
                ))
            }
            Some(VfsNamespaceEntry::Dir { ino, mtime_ns }) => Ok((
                vp,
                VfsStat {
                    ino: *ino,
                    filetype: WASI_FILETYPE_DIRECTORY,
                    nlink: 2,
                    size: 0,
                    mtime_ns: *mtime_ns,
                },
            )),
            Some(VfsNamespaceEntry::Symlink {
                ino,
                target,
                mtime_ns,
            }) => Ok((
                vp,
                VfsStat {
                    ino: *ino,
                    filetype: WASI_FILETYPE_SYMBOLIC_LINK,
                    nlink: 1,
                    size: u64::try_from(target.len()).unwrap_or(0),
                    mtime_ns: *mtime_ns,
                },
            )),
            Some(VfsNamespaceEntry::Tombstone) => Err(WASI_ENOENT),
            None => {
                if self.base.dirs.contains(&vp) {
                    Ok((
                        vp.clone(),
                        VfsStat {
                            ino: Self::deterministic_base_ino(&vp),
                            filetype: WASI_FILETYPE_DIRECTORY,
                            nlink: 2,
                            size: 0,
                            mtime_ns: now_ns,
                        },
                    ))
                } else if let Some(b) = self.base.files.get(&vp) {
                    Ok((
                        vp.clone(),
                        VfsStat {
                            ino: Self::deterministic_base_ino(&vp),
                            filetype: WASI_FILETYPE_REGULAR_FILE,
                            nlink: 1,
                            size: u64::try_from(b.len()).unwrap_or(u64::MAX),
                            mtime_ns: now_ns,
                        },
                    ))
                } else {
                    Err(WASI_ENOENT)
                }
            }
        }
    }

    /// Opens or creates a file or directory (`path_open` / `path_open2`), enforcing
    /// [`VfsResourceQuota`] and allocating the lowest available descriptor `>= 4`.
    #[allow(clippy::too_many_arguments)]
    pub fn path_open(
        &mut self,
        dirfd: i32,
        raw_path: &str,
        oflags: u16,
        rights_base: u64,
        rights_inheriting: u64,
        fdflags: u16,
        cloexec: bool,
        now_ns: u64,
    ) -> Result<i32, i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, raw_path)?;
        let vp = self.resolve_symlinks(&norm, true)?;

        let o_creat = (oflags & WASI_OFLAGS_CREAT) != 0;
        let o_dir = (oflags & WASI_OFLAGS_DIRECTORY) != 0;
        let o_excl = (oflags & WASI_OFLAGS_EXCL) != 0;
        let o_trunc = (oflags & WASI_OFLAGS_TRUNC) != 0;

        // Check FD table quota BEFORE performing `O_CREAT` or `O_TRUNC` mutations!
        let new_fd = self.alloc_lowest_free_fd(4)?;

        if self.is_dir(&vp) {
            if o_creat && o_excl {
                return Err(WASI_EEXIST);
            }
            if o_trunc || (o_creat && !o_dir) {
                return Err(WASI_EISDIR);
            }
            let dir_ino = match self.entries.get(&vp) {
                Some(VfsNamespaceEntry::Dir { ino, .. }) => *ino,
                _ => Self::deterministic_base_ino(&vp),
            };
            let ofd_id = self.alloc_ofd_id();
            self.open_files.insert(
                ofd_id,
                VfsOpenFileDescription {
                    id: ofd_id,
                    target: OpenFileTarget::Directory {
                        path: vp,
                        ino: dir_ino,
                    },
                    access_mode: VfsAccessMode::ReadOnly,
                    status_flags: fdflags,
                    offset: 0,
                    advisory_lock: VfsAdvisoryLock::Unlocked,
                    fd_refcount: 1,
                },
            );
            self.fds.insert(
                new_fd,
                VfsFdEntry {
                    ofd_id,
                    cloexec,
                    ephemeral: false,
                    rights_base,
                    rights_inheriting,
                },
            );
            return Ok(new_fd);
        }

        if o_dir {
            return Err(WASI_ENOTDIR);
        }

        let want_write = (rights_base & WASI_RIGHTS_FD_WRITE) != 0;
        let want_read = (rights_base & WASI_RIGHTS_FD_READ) != 0 || rights_base == 0;
        let access_mode = match (want_read, want_write) {
            (true, true) => VfsAccessMode::ReadWrite,
            (false, true) => VfsAccessMode::WriteOnly,
            (_, false) => VfsAccessMode::ReadOnly,
        };

        let existing_ino = self.ensure_base_file_materialized(&vp, now_ns);
        let inode_id = if let Some(ino) = existing_ino {
            if o_creat && o_excl {
                return Err(WASI_EEXIST);
            }
            if o_trunc {
                if let Some(inode) = self.inodes.get_mut(&ino) {
                    if inode.dirty_overlay {
                        let old_len = u64::try_from(inode.data.len()).unwrap_or(0);
                        self.overlay_bytes_used = self.overlay_bytes_used.saturating_sub(old_len);
                    }
                    if self.zero_on_drop
                        && let Some(vec_mut) = Arc::get_mut(&mut inode.data)
                    {
                        let _ = scrub_slice_safe(vec_mut);
                    }
                    inode.dirty_overlay = true;
                    inode.data = Arc::new(Vec::new());
                    inode.mtime_ns = now_ns;
                }
            }
            ino
        } else {
            if !o_creat {
                return Err(WASI_ENOENT);
            }
            if !self.parent_exists_as_dir(&vp) {
                return Err(WASI_ENOENT);
            }
            self.check_new_overlay_entry_quota(&vp)?;
            let ino = self.alloc_ino();
            self.inodes.insert(
                ino,
                VfsFileInode {
                    ino,
                    data: Arc::new(Vec::new()),
                    nlink: 1,
                    open_refcount: 0,
                    dirty_overlay: true,
                    mtime_ns: now_ns,
                },
            );
            self.entries.insert(vp.clone(), VfsNamespaceEntry::File(ino));
            ino
        };

        if let Some(inode) = self.inodes.get_mut(&inode_id) {
            inode.open_refcount += 1;
        }
        let ofd_id = self.alloc_ofd_id();
        self.open_files.insert(
            ofd_id,
            VfsOpenFileDescription {
                id: ofd_id,
                target: OpenFileTarget::RegularFile {
                    inode_id,
                    opened_path: vp,
                },
                access_mode,
                status_flags: fdflags,
                offset: 0,
                advisory_lock: VfsAdvisoryLock::Unlocked,
                fd_refcount: 1,
            },
        );
        self.fds.insert(
            new_fd,
            VfsFdEntry {
                ofd_id,
                cloexec,
                ephemeral: false,
                rights_base,
                rights_inheriting,
            },
        );
        Ok(new_fd)
    }

    /// Sequential read (`fd_read`) up to `max_len` bytes, advancing the shared open-file offset.
    pub fn fd_read_bytes(&mut self, fd: i32, max_len: usize) -> Result<Vec<u8>, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        if !ofd.access_mode.can_read() {
            return Err(WASI_EBADF);
        }
        match &ofd.target {
            OpenFileTarget::Stdio(0) => Ok(Vec::new()),
            OpenFileTarget::Stdio(_) => Err(WASI_EBADF),
            OpenFileTarget::Directory { .. } => Err(WASI_EISDIR),
            OpenFileTarget::RegularFile { inode_id, .. } => {
                let inode = self.inodes.get(inode_id).ok_or(WASI_EIO)?;
                let cur_off = usize::try_from(ofd.offset).unwrap_or(usize::MAX);
                if cur_off >= inode.data.len() || max_len == 0 {
                    return Ok(Vec::new());
                }
                let take = max_len.min(inode.data.len() - cur_off);
                let out = inode.data[cur_off..cur_off + take].to_vec();
                let take_u64 = u64::try_from(take).unwrap_or(0);
                if let Some(ofd_mut) = self.open_files.get_mut(&fde.ofd_id) {
                    ofd_mut.offset = ofd_mut.offset.saturating_add(take_u64);
                }
                Ok(out)
            }
        }
    }

    /// Positional read (`fd_pread`) at `offset` up to `max_len` bytes **without** modifying the
    /// open file description's sequential offset (required by SQLite `unixRead` / WAL mode).
    pub fn fd_pread_bytes(&self, fd: i32, offset: u64, max_len: usize) -> Result<Vec<u8>, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        if !ofd.access_mode.can_read() {
            return Err(WASI_EBADF);
        }
        match &ofd.target {
            OpenFileTarget::Stdio(_) => Err(WASI_ESPIPE),
            OpenFileTarget::Directory { .. } => Err(WASI_EISDIR),
            OpenFileTarget::RegularFile { inode_id, .. } => {
                let inode = self.inodes.get(inode_id).ok_or(WASI_EIO)?;
                let off = usize::try_from(offset).unwrap_or(usize::MAX);
                if off >= inode.data.len() || max_len == 0 {
                    return Ok(Vec::new());
                }
                let take = max_len.min(inode.data.len() - off);
                Ok(inode.data[off..off + take].to_vec())
            }
        }
    }

    /// Sequential write (`fd_write`) honoring `WASI_FDFLAGS_APPEND`, advancing the shared
    /// open-file offset, and enforcing [`VfsResourceQuota`] (`EFBIG` / `ENOSPC`) atomically.
    pub fn fd_write_bytes(&mut self, fd: i32, data: &[u8], now_ns: u64) -> Result<usize, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let (target, can_w, is_append, cur_offset) = {
            let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
                return Err(WASI_EBADF);
            };
            (
                ofd.target.clone(),
                ofd.access_mode.can_write(),
                (ofd.status_flags & WASI_FDFLAGS_APPEND) != 0,
                ofd.offset,
            )
        };
        if !can_w {
            return Err(WASI_EBADF);
        }
        match target {
            OpenFileTarget::Stdio(1) => {
                self.stdout_buf.extend_from_slice(data);
                Ok(data.len())
            }
            OpenFileTarget::Stdio(2) => {
                self.stderr_buf.extend_from_slice(data);
                Ok(data.len())
            }
            OpenFileTarget::Stdio(_) => Err(WASI_EBADF),
            OpenFileTarget::Directory { .. } => Err(WASI_EISDIR),
            OpenFileTarget::RegularFile { inode_id, .. } => {
                let cur_len = self
                    .inodes
                    .get(&inode_id)
                    .map(|i| u64::try_from(i.data.len()).unwrap_or(u64::MAX))
                    .ok_or(WASI_EIO)?;
                let write_off = if is_append { cur_len } else { cur_offset };
                let new_off = self.write_inode_at(inode_id, write_off, data, now_ns)?;
                if let Some(ofd_mut) = self.open_files.get_mut(&fde.ofd_id) {
                    ofd_mut.offset = new_off;
                }
                Ok(data.len())
            }
        }
    }

    /// Positional write (`fd_pwrite`) at `offset` **without** modifying the open file
    /// description's sequential offset (required by SQLite `unixWrite` / WAL / SHM mode),
    /// enforcing [`VfsResourceQuota`] atomically.
    pub fn fd_pwrite_bytes(
        &mut self,
        fd: i32,
        offset: u64,
        data: &[u8],
        now_ns: u64,
    ) -> Result<usize, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let (target, can_w) = {
            let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
                return Err(WASI_EBADF);
            };
            (ofd.target.clone(), ofd.access_mode.can_write())
        };
        if !can_w {
            return Err(WASI_EBADF);
        }
        match target {
            OpenFileTarget::Stdio(_) => Err(WASI_ESPIPE),
            OpenFileTarget::Directory { .. } => Err(WASI_EISDIR),
            OpenFileTarget::RegularFile { inode_id, .. } => {
                let _ = self.write_inode_at(inode_id, offset, data, now_ns)?;
                Ok(data.len())
            }
        }
    }

    fn write_inode_at(
        &mut self,
        inode_id: u64,
        offset: u64,
        data: &[u8],
        now_ns: u64,
    ) -> Result<u64, i32> {
        let data_len_u64 = u64::try_from(data.len()).map_err(|_| WASI_EFBIG)?;
        let end_u64 = offset.checked_add(data_len_u64).ok_or(WASI_EFBIG)?;
        if end_u64 > self.quota.max_single_file_bytes {
            return Err(WASI_EFBIG);
        }
        let end_usize = usize::try_from(end_u64).map_err(|_| WASI_EFBIG)?;
        let off_usize = usize::try_from(offset).map_err(|_| WASI_EFBIG)?;

        let (old_charged, cur_len_u64) = {
            let inode = self.inodes.get(&inode_id).ok_or(WASI_EIO)?;
            let cur_u64 = u64::try_from(inode.data.len()).unwrap_or(u64::MAX);
            let charged = if inode.dirty_overlay { cur_u64 } else { 0 };
            (charged, cur_u64)
        };
        let new_file_len_u64 = cur_len_u64.max(end_u64);
        if new_file_len_u64 > self.quota.max_single_file_bytes {
            return Err(WASI_EFBIG);
        }
        let next_overlay_bytes = self
            .overlay_bytes_used
            .saturating_sub(old_charged)
            .checked_add(new_file_len_u64)
            .ok_or(WASI_ENOSPC)?;
        if next_overlay_bytes > self.quota.max_overlay_bytes {
            return Err(WASI_ENOSPC);
        }

        let inode = self.inodes.get_mut(&inode_id).ok_or(WASI_EIO)?;
        let vec_mut = Arc::make_mut(&mut inode.data);
        if end_usize > vec_mut.len() {
            vec_mut.resize(end_usize, 0);
        }
        if !data.is_empty() {
            vec_mut[off_usize..end_usize].copy_from_slice(data);
        }
        inode.dirty_overlay = true;
        inode.mtime_ns = now_ns;
        self.overlay_bytes_used = next_overlay_bytes;
        Ok(end_u64)
    }

    /// Updates the shared file offset (`fd_seek`: `whence` `0 = SET`, `1 = CUR`, `2 = END`).
    pub fn fd_seek(&mut self, fd: i32, delta: i64, whence: u8) -> Result<u64, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let (cur_off, file_size) = {
            let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
                return Err(WASI_EBADF);
            };
            match &ofd.target {
                OpenFileTarget::Stdio(_) => return Err(WASI_ESPIPE),
                OpenFileTarget::Directory { .. } => return Err(WASI_EISDIR),
                OpenFileTarget::RegularFile { inode_id, .. } => {
                    let inode = self.inodes.get(inode_id).ok_or(WASI_EIO)?;
                    let sz = i64::try_from(inode.data.len()).map_err(|_| WASI_EOVERFLOW)?;
                    let cur = i64::try_from(ofd.offset).map_err(|_| WASI_EOVERFLOW)?;
                    (cur, sz)
                }
            }
        };
        let base = match whence {
            0 => 0i64,
            1 => cur_off,
            2 => file_size,
            _ => return Err(WASI_EINVAL),
        };
        let next = base.checked_add(delta).ok_or(WASI_EOVERFLOW)?;
        if next < 0 {
            return Err(WASI_EINVAL);
        }
        let next_u64 = u64::try_from(next).map_err(|_| WASI_EINVAL)?;
        if let Some(ofd_mut) = self.open_files.get_mut(&fde.ofd_id) {
            ofd_mut.offset = next_u64;
        }
        Ok(next_u64)
    }

    /// Reads the current shared file offset (`fd_tell`).
    pub fn fd_tell(&self, fd: i32) -> Result<u64, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        match ofd.target {
            OpenFileTarget::Stdio(_) => Err(WASI_ESPIPE),
            _ => Ok(ofd.offset),
        }
    }

    /// Queries [`VfsStat`] on an open descriptor (`fd_filestat_get`), working seamlessly even
    /// when the underlying file was unlinked while open (`nlink == 0`).
    pub fn fd_filestat_get(&self, fd: i32, now_ns: u64) -> Result<VfsStat, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        match &ofd.target {
            OpenFileTarget::Stdio(sid) => Ok(VfsStat {
                ino: u64::from(*sid) + 1,
                filetype: WASI_FILETYPE_CHARACTER_DEVICE,
                nlink: 1,
                size: 0,
                mtime_ns: 0,
            }),
            OpenFileTarget::Directory { ino, path } => {
                let mtime_ns = match self.entries.get(path) {
                    Some(VfsNamespaceEntry::Dir { mtime_ns, .. }) => *mtime_ns,
                    _ => now_ns,
                };
                Ok(VfsStat {
                    ino: *ino,
                    filetype: WASI_FILETYPE_DIRECTORY,
                    nlink: 2,
                    size: 0,
                    mtime_ns,
                })
            }
            OpenFileTarget::RegularFile { inode_id, .. } => {
                let inode = self.inodes.get(inode_id).ok_or(WASI_EIO)?;
                Ok(VfsStat {
                    ino: inode.ino,
                    filetype: WASI_FILETYPE_REGULAR_FILE,
                    nlink: u64::from(inode.nlink),
                    size: u64::try_from(inode.data.len()).unwrap_or(u64::MAX),
                    mtime_ns: inode.mtime_ns,
                })
            }
        }
    }

    /// Resizes an open regular file (`fd_filestat_set_size` / `ftruncate`), zero-extending on
    /// growth (enforcing `EFBIG` / `ENOSPC`) and crediting freed bytes back to
    /// `overlay_bytes_used` on shrink!
    pub fn fd_filestat_set_size(
        &mut self,
        fd: i32,
        new_size: u64,
        now_ns: u64,
    ) -> Result<(), i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let inode_id = {
            let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
                return Err(WASI_EBADF);
            };
            if !ofd.access_mode.can_write() {
                return Err(WASI_EBADF);
            }
            match &ofd.target {
                OpenFileTarget::RegularFile { inode_id, .. } => *inode_id,
                OpenFileTarget::Directory { .. } => return Err(WASI_EISDIR),
                OpenFileTarget::Stdio(_) => return Err(WASI_EINVAL),
            }
        };
        if new_size > self.quota.max_single_file_bytes {
            return Err(WASI_EFBIG);
        }
        let new_usize = usize::try_from(new_size).map_err(|_| WASI_EFBIG)?;

        let old_charged = {
            let inode = self.inodes.get(&inode_id).ok_or(WASI_EIO)?;
            if inode.dirty_overlay {
                u64::try_from(inode.data.len()).unwrap_or(0)
            } else {
                0
            }
        };
        let next_overlay_bytes = self
            .overlay_bytes_used
            .saturating_sub(old_charged)
            .checked_add(new_size)
            .ok_or(WASI_ENOSPC)?;
        if next_overlay_bytes > self.quota.max_overlay_bytes {
            return Err(WASI_ENOSPC);
        }

        let inode = self.inodes.get_mut(&inode_id).ok_or(WASI_EIO)?;
        let vec_mut = Arc::make_mut(&mut inode.data);
        if self.zero_on_drop && new_usize < vec_mut.len() {
            let _ = scrub_slice_safe(&mut vec_mut[new_usize..]);
        }
        vec_mut.resize(new_usize, 0);
        inode.dirty_overlay = true;
        inode.mtime_ns = now_ns;
        self.overlay_bytes_used = next_overlay_bytes;
        Ok(())
    }

    /// Pre-allocates `[offset .. offset + len)` on an open regular file (`fd_allocate`).
    pub fn fd_allocate(
        &mut self,
        fd: i32,
        offset: u64,
        len: u64,
        now_ns: u64,
    ) -> Result<(), i32> {
        let target_end = offset.checked_add(len).ok_or(WASI_EFBIG)?;
        let cur_stat = self.fd_filestat_get(fd, now_ns)?;
        if cur_stat.filetype != WASI_FILETYPE_REGULAR_FILE {
            return Err(WASI_EBADF);
        }
        if target_end > cur_stat.size {
            self.fd_filestat_set_size(fd, target_end, now_ns)?;
        }
        Ok(())
    }

    /// Updates modification timestamp on an open descriptor (`fd_filestat_set_times`).
    pub fn fd_filestat_set_times(&mut self, fd: i32, mtime_ns: u64) -> Result<(), i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        match &ofd.target {
            OpenFileTarget::RegularFile { inode_id, .. } => {
                if let Some(inode) = self.inodes.get_mut(inode_id) {
                    inode.mtime_ns = mtime_ns;
                }
                Ok(())
            }
            OpenFileTarget::Directory { path, ino } => {
                let p = path.clone();
                let id = *ino;
                self.entries
                    .insert(p, VfsNamespaceEntry::Dir { ino: id, mtime_ns });
                Ok(())
            }
            OpenFileTarget::Stdio(_) => Ok(()),
        }
    }

    /// Queries `(filetype, fdflags, rights_base, rights_inheriting)` for `fd` (`fd_fdstat_get`).
    pub fn fd_fdstat_get(&self, fd: i32) -> Result<(u8, u16, u64, u64), i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        let ftype = match ofd.target {
            OpenFileTarget::Stdio(_) => WASI_FILETYPE_CHARACTER_DEVICE,
            OpenFileTarget::Directory { .. } => WASI_FILETYPE_DIRECTORY,
            OpenFileTarget::RegularFile { .. } => WASI_FILETYPE_REGULAR_FILE,
        };
        Ok((ftype, ofd.status_flags, fde.rights_base, fde.rights_inheriting))
    }

    /// Updates `fdflags` (`APPEND`, `NONBLOCK`, `SYNC`, `DSYNC`) on `fd`'s underlying open file
    /// description (`fd_fdstat_set_flags`).
    pub fn fd_fdstat_set_flags(&mut self, fd: i32, fdflags: u16) -> Result<(), i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get_mut(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        ofd.status_flags = fdflags;
        Ok(())
    }

    /// Narrows WASI capability rights on `fd` (`fd_fdstat_set_rights`).
    pub fn fd_fdstat_set_rights(
        &mut self,
        fd: i32,
        rights_base: u64,
        rights_inheriting: u64,
    ) -> Result<(), i32> {
        let Some(fde) = self.fds.get_mut(&fd) else {
            return Err(WASI_EBADF);
        };
        fde.rights_base &= rights_base;
        fde.rights_inheriting &= rights_inheriting;
        Ok(())
    }

    /// Queries WASIX descriptor `FD_CLOEXEC` flag (`fd_fdflags_get`).
    pub fn fd_cloexec_get(&self, fd: i32) -> Result<bool, i32> {
        self.fds.get(&fd).map(|e| e.cloexec).ok_or(WASI_EBADF)
    }

    /// Sets WASIX descriptor `FD_CLOEXEC` flag (`fd_fdflags_set`).
    pub fn fd_cloexec_set(&mut self, fd: i32, cloexec: bool) -> Result<(), i32> {
        let Some(fde) = self.fds.get_mut(&fd) else {
            return Err(WASI_EBADF);
        };
        fde.cloexec = cloexec;
        Ok(())
    }

    /// Sets the per-world advisory lock state on `fd`'s open file description (`CHK-21`).
    pub fn fd_set_advisory_lock(&mut self, fd: i32, lock: VfsAdvisoryLock) -> Result<(), i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get_mut(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        ofd.advisory_lock = lock;
        Ok(())
    }

    /// Queries the per-world advisory lock state on `fd`.
    pub fn fd_get_advisory_lock(&self, fd: i32) -> Result<VfsAdvisoryLock, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        Ok(ofd.advisory_lock)
    }

    /// Duplicates `fd` onto the lowest available descriptor `>= 4` (`wasix_32v1::fd_dup`),
    /// sharing the same underlying [`VfsOpenFileDescription`] seek offset and status flags!
    pub fn fd_dup(&mut self, fd: i32) -> Result<i32, i32> {
        self.fd_dup_min(fd, 4, false)
    }

    /// Duplicates `fd` onto the lowest available descriptor `>= min_fd`
    /// (`wasix_32v1::fd_dup2` / `fcntl(F_DUPFD)`), enforcing `max_open_fds` (`EMFILE`).
    pub fn fd_dup_min(&mut self, fd: i32, min_fd: i32, cloexec: bool) -> Result<i32, i32> {
        let Some(&src_entry) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let new_fd = self.alloc_lowest_free_fd(min_fd)?;
        if let Some(ofd) = self.open_files.get_mut(&src_entry.ofd_id) {
            ofd.fd_refcount += 1;
        }
        self.fds.insert(
            new_fd,
            VfsFdEntry {
                ofd_id: src_entry.ofd_id,
                cloexec,
                ephemeral: src_entry.ephemeral,
                rights_base: src_entry.rights_base,
                rights_inheriting: src_entry.rights_inheriting,
            },
        );
        Ok(new_fd)
    }

    /// Atomically renumbers `from_fd` onto `to_fd` (`wasi_snapshot_preview1::fd_renumber`),
    /// closing any previous descriptor at `to_fd` and removing `from_fd`.
    pub fn fd_renumber(&mut self, from_fd: i32, to_fd: i32) -> Result<(), i32> {
        if to_fd < 0 {
            return Err(WASI_EBADF);
        }
        let Some(&from_entry) = self.fds.get(&from_fd) else {
            return Err(WASI_EBADF);
        };
        if from_fd == to_fd {
            return Ok(());
        }
        self.fds.remove(&from_fd);
        if let Some(old_to) = self.fds.insert(to_fd, from_entry) {
            self.release_fd_entry(old_to);
        }
        Ok(())
    }

    /// Closes `fd` (`fd_close`), releasing its open-file-description reference and reclaiming any
    /// `nlink == 0` anonymous inode (crediting its bytes back to `overlay_bytes_used`) once the
    /// final open descriptor closes!
    pub fn fd_close(&mut self, fd: i32) -> Result<(), i32> {
        if (0..=3).contains(&fd) {
            return if self.fds.contains_key(&fd) {
                Ok(())
            } else {
                Err(WASI_EBADF)
            };
        }
        let Some(removed) = self.fds.remove(&fd) else {
            return Err(WASI_EBADF);
        };
        self.release_fd_entry(removed);
        Ok(())
    }

    /// Lists `(entry_name, inode_id, wasi_filetype)` inside an open directory descriptor (`fd_readdir`).
    pub fn fd_readdir(&self, fd: i32) -> Result<Vec<(String, u64, u8)>, i32> {
        let Some(&fde) = self.fds.get(&fd) else {
            return Err(WASI_EBADF);
        };
        let Some(ofd) = self.open_files.get(&fde.ofd_id) else {
            return Err(WASI_EBADF);
        };
        let (dir, dir_ino) = match &ofd.target {
            OpenFileTarget::Directory { path, ino } => (path.clone(), *ino),
            _ => return Err(WASI_ENOTDIR),
        };
        let prefix = if dir == "/" {
            "/".to_string()
        } else {
            format!("{dir}/")
        };

        let mut names: BTreeMap<String, (u64, u8)> = BTreeMap::new();
        for d in &self.base.dirs {
            if let Some(rest) = d.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                names.insert(
                    rest.to_string(),
                    (Self::deterministic_base_ino(d), WASI_FILETYPE_DIRECTORY),
                );
            }
        }
        for f in self.base.files.keys() {
            if let Some(rest) = f.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                names.insert(
                    rest.to_string(),
                    (Self::deterministic_base_ino(f), WASI_FILETYPE_REGULAR_FILE),
                );
            }
        }
        for (op, oe) in &self.entries {
            if let Some(rest) = op.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                match oe {
                    VfsNamespaceEntry::Dir { ino, .. } => {
                        names.insert(rest.to_string(), (*ino, WASI_FILETYPE_DIRECTORY));
                    }
                    VfsNamespaceEntry::File(ino) => {
                        names.insert(rest.to_string(), (*ino, WASI_FILETYPE_REGULAR_FILE));
                    }
                    VfsNamespaceEntry::Symlink { ino, .. } => {
                        names.insert(rest.to_string(), (*ino, WASI_FILETYPE_SYMBOLIC_LINK));
                    }
                    VfsNamespaceEntry::Tombstone => {
                        names.remove(rest);
                    }
                }
            }
        }

        let mut list = Vec::with_capacity(2 + names.len());
        list.push((".".to_string(), dir_ino, WASI_FILETYPE_DIRECTORY));
        list.push(("..".to_string(), dir_ino, WASI_FILETYPE_DIRECTORY));
        for (name, (ino, ft)) in names {
            list.push((name, ino, ft));
        }
        Ok(list)
    }

    /// Creates a new directory (`path_create_directory`), returning [`WASI_EEXIST`] if the target
    /// already exists, [`WASI_ENOENT`] if parent does not exist, and [`WASI_ENOSPC`] on entry quota.
    pub fn path_create_directory(
        &mut self,
        dirfd: i32,
        raw_path: &str,
        now_ns: u64,
    ) -> Result<(), i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, raw_path)?;
        let vp = self.resolve_symlinks(&norm, false)?;
        if self.path_filestat_get(3, &vp, false, now_ns).is_ok() {
            return Err(WASI_EEXIST);
        }
        if !self.parent_exists_as_dir(&vp) {
            return Err(WASI_ENOENT);
        }
        self.check_new_overlay_entry_quota(&vp)?;
        let ino = self.alloc_ino();
        self.entries
            .insert(vp, VfsNamespaceEntry::Dir { ino, mtime_ns: now_ns });
        Ok(())
    }

    fn dir_is_empty(&self, dir_path: &str) -> bool {
        let prefix = if dir_path == "/" {
            "/".to_string()
        } else {
            format!("{dir_path}/")
        };
        for d in &self.base.dirs {
            if let Some(rest) = d.strip_prefix(&prefix)
                && !rest.is_empty()
                && !matches!(self.entries.get(d), Some(VfsNamespaceEntry::Tombstone))
            {
                return false;
            }
        }
        for f in self.base.files.keys() {
            if let Some(rest) = f.strip_prefix(&prefix)
                && !rest.is_empty()
                && !matches!(self.entries.get(f), Some(VfsNamespaceEntry::Tombstone))
            {
                return false;
            }
        }
        for (op, oe) in &self.entries {
            if let Some(rest) = op.strip_prefix(&prefix)
                && !rest.is_empty()
                && !matches!(oe, VfsNamespaceEntry::Tombstone)
            {
                return false;
            }
        }
        true
    }

    /// Removes an empty directory (`path_remove_directory`), returning [`WASI_ENOTDIR`] on files
    /// and [`WASI_ENOTEMPTY`] (`55`) on non-empty directories.
    pub fn path_remove_directory(&mut self, dirfd: i32, raw_path: &str) -> Result<(), i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, raw_path)?;
        let vp = self.resolve_symlinks(&norm, false)?;
        if vp == "/" {
            return Err(WASI_EPERM);
        }
        let (_, st) = self.path_filestat_get(3, &vp, false, 0)?;
        if st.filetype != WASI_FILETYPE_DIRECTORY {
            return Err(WASI_ENOTDIR);
        }
        if !self.dir_is_empty(&vp) {
            return Err(WASI_ENOTEMPTY);
        }
        if self.base_has_any(&vp) {
            self.entries.insert(vp, VfsNamespaceEntry::Tombstone);
        } else {
            self.entries.remove(&vp);
        }
        Ok(())
    }

    /// Unlinks a regular file or symbolic link (`path_unlink_file`).
    ///
    /// If one or more open file descriptions still reference the unlinked inode, the inode
    /// transitions to `nlink == 0` and survives anonymously until the last open FD closes!
    pub fn path_unlink_file(&mut self, dirfd: i32, raw_path: &str) -> Result<(), i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, raw_path)?;
        let vp = self.resolve_symlinks(&norm, false)?;
        let (_, st) = self.path_filestat_get(3, &vp, false, 0)?;
        if st.filetype == WASI_FILETYPE_DIRECTORY {
            return Err(WASI_EISDIR);
        }

        let unlinked_ino = match self.entries.remove(&vp) {
            Some(VfsNamespaceEntry::File(ino)) => Some(ino),
            Some(VfsNamespaceEntry::Symlink { .. }) => None,
            Some(other) => {
                self.entries.insert(vp, other);
                return Err(WASI_EISDIR);
            }
            None => None,
        };
        if self.base_has_any(&vp) {
            self.entries.insert(vp, VfsNamespaceEntry::Tombstone);
        }
        if let Some(ino) = unlinked_ino {
            if let Some(inode) = self.inodes.get_mut(&ino) {
                inode.nlink = inode.nlink.saturating_sub(1);
            }
            self.gc_inode_if_dead(ino);
        }
        Ok(())
    }

    /// Atomically renames `old_raw` to `new_raw` (`path_rename`), supporting atomic replacement
    /// of an existing file (keeping any open FDs on the replaced file alive on their old inode!).
    pub fn path_rename(
        &mut self,
        old_dirfd: i32,
        old_raw: &str,
        new_dirfd: i32,
        new_raw: &str,
        now_ns: u64,
    ) -> Result<(), i32> {
        let old_norm = self.resolve_dirfd_and_raw(old_dirfd, old_raw)?;
        let old_vp = self.resolve_symlinks(&old_norm, false)?;
        let new_norm = self.resolve_dirfd_and_raw(new_dirfd, new_raw)?;
        let new_vp = self.resolve_symlinks(&new_norm, false)?;

        if old_vp == "/" || new_vp == "/" {
            return Err(WASI_EPERM);
        }
        let (_, old_st) = self.path_filestat_get(3, &old_vp, false, now_ns)?;
        if old_vp == new_vp {
            return Ok(());
        }
        if !self.parent_exists_as_dir(&new_vp) {
            return Err(WASI_ENOENT);
        }

        if old_st.filetype == WASI_FILETYPE_DIRECTORY {
            if new_vp.starts_with(&format!("{old_vp}/")) {
                return Err(WASI_EINVAL);
            }
            if let Ok((_, dst_st)) = self.path_filestat_get(3, &new_vp, false, now_ns) {
                if dst_st.filetype != WASI_FILETYPE_DIRECTORY {
                    return Err(WASI_ENOTDIR);
                }
                if !self.dir_is_empty(&new_vp) {
                    return Err(WASI_ENOTEMPTY);
                }
            }
            // Materialize any base files under `old_vp` before moving prefix.
            let old_prefix = format!("{old_vp}/");
            let base_dirs_to_move: Vec<String> = self
                .base
                .dirs
                .iter()
                .filter(|d| *d == &old_vp || d.starts_with(&old_prefix))
                .cloned()
                .collect();
            for bd in base_dirs_to_move {
                if !self.entries.contains_key(&bd) {
                    let ino = self.alloc_ino();
                    self.entries.insert(
                        bd,
                        VfsNamespaceEntry::Dir {
                            ino,
                            mtime_ns: now_ns,
                        },
                    );
                }
            }
            let base_files_to_move: Vec<String> = self
                .base
                .files
                .keys()
                .filter(|f| f.starts_with(&old_prefix))
                .cloned()
                .collect();
            for bf in base_files_to_move {
                let _ = self.ensure_base_file_materialized(&bf, now_ns);
            }

            let keys_to_move: Vec<String> = self
                .entries
                .keys()
                .filter(|k| *k == &old_vp || k.starts_with(&old_prefix))
                .cloned()
                .collect();
            let mut moved = Vec::with_capacity(keys_to_move.len());
            for k in keys_to_move {
                if let Some(entry) = self.entries.remove(&k) {
                    if self.base_has_any(&k) {
                        self.entries.insert(k.clone(), VfsNamespaceEntry::Tombstone);
                    }
                    if !matches!(entry, VfsNamespaceEntry::Tombstone) {
                        let dst_k = if k == old_vp {
                            new_vp.clone()
                        } else {
                            format!("{new_vp}{}", &k[old_vp.len()..])
                        };
                        moved.push((dst_k, entry));
                    }
                }
            }
            for (dst_k, entry) in moved {
                self.entries.insert(dst_k, entry);
            }
            return Ok(());
        }

        // Regular file or symlink rename:
        if let Ok((_, dst_st)) = self.path_filestat_get(3, &new_vp, false, now_ns) {
            if dst_st.filetype == WASI_FILETYPE_DIRECTORY {
                return Err(WASI_EISDIR);
            }
            self.path_unlink_file(3, &new_vp)?;
        }

        if old_st.filetype == WASI_FILETYPE_REGULAR_FILE {
            let _ = self.ensure_base_file_materialized(&old_vp, now_ns);
        }
        let Some(entry) = self.entries.remove(&old_vp) else {
            return Err(WASI_ENOENT);
        };
        if self.base_has_any(&old_vp) {
            self.entries.insert(old_vp, VfsNamespaceEntry::Tombstone);
        }
        self.entries.insert(new_vp, entry);
        Ok(())
    }

    /// Creates a hard link `new_raw` pointing to the same regular-file inode as `old_raw` (`path_link`).
    pub fn path_link(
        &mut self,
        old_dirfd: i32,
        old_raw: &str,
        new_dirfd: i32,
        new_raw: &str,
        now_ns: u64,
    ) -> Result<(), i32> {
        let old_norm = self.resolve_dirfd_and_raw(old_dirfd, old_raw)?;
        let old_vp = self.resolve_symlinks(&old_norm, true)?;
        let new_norm = self.resolve_dirfd_and_raw(new_dirfd, new_raw)?;
        let new_vp = self.resolve_symlinks(&new_norm, false)?;

        if self.path_filestat_get(3, &new_vp, false, now_ns).is_ok() {
            return Err(WASI_EEXIST);
        }
        if !self.parent_exists_as_dir(&new_vp) {
            return Err(WASI_ENOENT);
        }
        let (_, st) = self.path_filestat_get(3, &old_vp, true, now_ns)?;
        if st.filetype != WASI_FILETYPE_REGULAR_FILE {
            return Err(WASI_EPERM);
        }
        self.check_new_overlay_entry_quota(&new_vp)?;
        let ino = self
            .ensure_base_file_materialized(&old_vp, now_ns)
            .ok_or(WASI_ENOENT)?;
        if let Some(inode) = self.inodes.get_mut(&ino) {
            inode.nlink += 1;
        }
        self.entries.insert(new_vp, VfsNamespaceEntry::File(ino));
        Ok(())
    }

    /// Creates a symbolic link at `link_raw` pointing to `target` (`path_symlink`).
    pub fn path_symlink(
        &mut self,
        target: &str,
        dirfd: i32,
        link_raw: &str,
        now_ns: u64,
    ) -> Result<(), i32> {
        if target.is_empty() || target.len() > MAX_VFS_PATH_BYTES || target.as_bytes().contains(&0)
        {
            return Err(WASI_EINVAL);
        }
        let norm = self.resolve_dirfd_and_raw(dirfd, link_raw)?;
        let vp = self.resolve_symlinks(&norm, false)?;
        if self.path_filestat_get(3, &vp, false, now_ns).is_ok() {
            return Err(WASI_EEXIST);
        }
        if !self.parent_exists_as_dir(&vp) {
            return Err(WASI_ENOENT);
        }
        self.check_new_overlay_entry_quota(&vp)?;
        let ino = self.alloc_ino();
        self.entries.insert(
            vp,
            VfsNamespaceEntry::Symlink {
                ino,
                target: target.to_string(),
                mtime_ns: now_ns,
            },
        );
        Ok(())
    }

    /// Reads the target string of a symbolic link (`path_readlink`).
    pub fn path_readlink(&self, dirfd: i32, link_raw: &str) -> Result<String, i32> {
        let norm = self.resolve_dirfd_and_raw(dirfd, link_raw)?;
        let vp = self.resolve_symlinks(&norm, false)?;
        match self.entries.get(&vp) {
            Some(VfsNamespaceEntry::Symlink { target, .. }) => Ok(target.clone()),
            Some(VfsNamespaceEntry::Tombstone) => Err(WASI_ENOENT),
            Some(_) => Err(WASI_EINVAL),
            None => {
                if self.base_has_any(&vp) {
                    Err(WASI_EINVAL)
                } else {
                    Err(WASI_ENOENT)
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Binary Checkpoint Serialization & Deserialization (`ENG-08` / `CHK-06`)
    // ------------------------------------------------------------------------

    /// Deterministically serializes the entire [`CowOverlayVfs`] (quotas, namespace entries,
    /// overlay file inodes including `nlink == 0` anonymous open files, two-level POSIX FD/OFD
    /// graph preserving `dup` shared offsets, and stdio buffers) to bytes (`ENG-08` / `CHK-13`).
    ///
    /// Clean read-only base inodes (`!dirty_overlay`) omit duplicating base file bytes on disk
    /// when `self.base.files` still contains their path, re-attaching from `base` on decode!
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        fn put_u8(out: &mut Vec<u8>, v: u8) {
            out.push(v);
        }
        fn put_u16(out: &mut Vec<u8>, v: u16) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn put_u32(out: &mut Vec<u8>, v: u32) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn put_i32(out: &mut Vec<u8>, v: i32) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn put_u64(out: &mut Vec<u8>, v: u64) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn put_bytes(out: &mut Vec<u8>, b: &[u8]) -> Result<(), String> {
            let len = u32::try_from(b.len()).map_err(|_| "VFS byte field exceeds u32")?;
            put_u32(out, len);
            out.extend_from_slice(b);
            Ok(())
        }
        fn put_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
            put_bytes(out, s.as_bytes())
        }

        // Map clean read-only base inodes back to their base path when available to avoid storing
        // duplicate immutable base stdlib bytes in checkpoints.
        let mut clean_base_paths: BTreeMap<u64, String> = BTreeMap::new();
        for (p, e) in &self.entries {
            if let VfsNamespaceEntry::File(ino) = e
                && let Some(inode) = self.inodes.get(ino)
                && !inode.dirty_overlay
                && self.base.files.contains_key(p)
            {
                clean_base_paths.insert(*ino, p.clone());
            }
        }

        let mut out = Vec::with_capacity(1024);
        out.extend_from_slice(&COW_VFS_WIRE_MAGIC);
        put_u64(
            &mut out,
            u64::try_from(self.quota.max_open_fds).map_err(|_| "quota overflow")?,
        );
        put_u64(&mut out, self.quota.max_overlay_bytes);
        put_u64(&mut out, self.quota.max_single_file_bytes);
        put_u64(
            &mut out,
            u64::try_from(self.quota.max_overlay_entries).map_err(|_| "quota overflow")?,
        );
        put_u64(&mut out, self.overlay_bytes_used);
        put_u64(&mut out, self.next_ino);
        put_u64(&mut out, self.next_ofd_id);
        put_bytes(&mut out, &self.stdout_buf)?;
        put_bytes(&mut out, &self.stderr_buf)?;

        let ino_cnt = u32::try_from(self.inodes.len()).map_err(|_| "inode count overflow")?;
        put_u32(&mut out, ino_cnt);
        for inode in self.inodes.values() {
            put_u64(&mut out, inode.ino);
            put_u32(&mut out, inode.nlink);
            put_u32(&mut out, inode.open_refcount);
            put_u8(&mut out, u8::from(inode.dirty_overlay));
            put_u64(&mut out, inode.mtime_ns);
            if !inode.dirty_overlay
                && let Some(bp) = clean_base_paths.get(&inode.ino)
            {
                put_u8(&mut out, 0); // clean base reference
                put_str(&mut out, bp)?;
            } else {
                put_u8(&mut out, 1); // inline bytes
                put_bytes(&mut out, &inode.data)?;
            }
        }

        let ent_cnt = u32::try_from(self.entries.len()).map_err(|_| "entries count overflow")?;
        put_u32(&mut out, ent_cnt);
        for (path, entry) in &self.entries {
            put_str(&mut out, path)?;
            match entry {
                VfsNamespaceEntry::File(ino) => {
                    put_u8(&mut out, 1);
                    put_u64(&mut out, *ino);
                }
                VfsNamespaceEntry::Dir { ino, mtime_ns } => {
                    put_u8(&mut out, 2);
                    put_u64(&mut out, *ino);
                    put_u64(&mut out, *mtime_ns);
                }
                VfsNamespaceEntry::Symlink {
                    ino,
                    target,
                    mtime_ns,
                } => {
                    put_u8(&mut out, 3);
                    put_u64(&mut out, *ino);
                    put_str(&mut out, target)?;
                    put_u64(&mut out, *mtime_ns);
                }
                VfsNamespaceEntry::Tombstone => {
                    put_u8(&mut out, 4);
                }
            }
        }

        let ofd_cnt = u32::try_from(self.open_files.len()).map_err(|_| "ofd count overflow")?;
        put_u32(&mut out, ofd_cnt);
        for ofd in self.open_files.values() {
            put_u64(&mut out, ofd.id);
            match &ofd.target {
                OpenFileTarget::Stdio(sid) => {
                    put_u8(&mut out, 0);
                    put_u8(&mut out, *sid);
                }
                OpenFileTarget::Directory { path, ino } => {
                    put_u8(&mut out, 1);
                    put_str(&mut out, path)?;
                    put_u64(&mut out, *ino);
                }
                OpenFileTarget::RegularFile {
                    inode_id,
                    opened_path,
                } => {
                    put_u8(&mut out, 2);
                    put_u64(&mut out, *inode_id);
                    put_str(&mut out, opened_path)?;
                }
            }
            put_u8(&mut out, ofd.access_mode.to_tag());
            put_u16(&mut out, ofd.status_flags);
            put_u64(&mut out, ofd.offset);
            put_u8(&mut out, ofd.advisory_lock.to_tag());
            put_u32(&mut out, ofd.fd_refcount);
        }

        let fd_cnt = u32::try_from(self.fds.len()).map_err(|_| "fd count overflow")?;
        put_u32(&mut out, fd_cnt);
        for (&fd, fde) in &self.fds {
            put_i32(&mut out, fd);
            put_u64(&mut out, fde.ofd_id);
            let fl_bits = u8::from(fde.cloexec) | (u8::from(fde.ephemeral) << 1);
            put_u8(&mut out, fl_bits);
            put_u64(&mut out, fde.rights_base);
            put_u64(&mut out, fde.rights_inheriting);
        }
        Ok(out)
    }

    /// Reconstructs a [`CowOverlayVfs`] from bytes emitted by [`Self::encode`], re-attaching the
    /// shared read-only `base` layer in `O(1)`.
    pub fn decode(base: Arc<VfsBaseLayer>, bytes: &[u8]) -> Result<Self, String> {
        let mut pos = 0usize;
        let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
            if pos.checked_add(n).is_none_or(|end| end > bytes.len()) {
                return Err("truncated CowOverlayVfs stream".to_string());
            }
            let s = &bytes[*pos..*pos + n];
            *pos += n;
            Ok(s)
        };
        let get_u8 = |pos: &mut usize| -> Result<u8, String> { Ok(take(pos, 1)?[0]) };
        let get_u16 = |pos: &mut usize| -> Result<u16, String> {
            let b = take(pos, 2)?;
            Ok(u16::from_le_bytes([b[0], b[1]]))
        };
        let get_u32 = |pos: &mut usize| -> Result<u32, String> {
            let b = take(pos, 4)?;
            Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let get_i32 = |pos: &mut usize| -> Result<i32, String> {
            let b = take(pos, 4)?;
            Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let get_u64 = |pos: &mut usize| -> Result<u64, String> {
            let b = take(pos, 8)?;
            Ok(u64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ]))
        };
        let get_bytes = |pos: &mut usize| -> Result<Vec<u8>, String> {
            let len = usize::try_from(get_u32(pos)?).map_err(|_| "byte len overflow")?;
            Ok(take(pos, len)?.to_vec())
        };
        let get_str = |pos: &mut usize| -> Result<String, String> {
            let len = usize::try_from(get_u32(pos)?).map_err(|_| "str len overflow")?;
            std::str::from_utf8(take(pos, len)?)
                .map(|s| s.to_string())
                .map_err(|e| format!("invalid UTF-8 in CowOverlayVfs: {e}"))
        };

        if take(&mut pos, 8)? != COW_VFS_WIRE_MAGIC {
            return Err("invalid CowOverlayVfs magic: expected `COWVFS01`".to_string());
        }
        let max_open_fds = usize::try_from(get_u64(&mut pos)?).map_err(|_| "quota overflow")?;
        let max_overlay_bytes = get_u64(&mut pos)?;
        let max_single_file_bytes = get_u64(&mut pos)?;
        let max_overlay_entries =
            usize::try_from(get_u64(&mut pos)?).map_err(|_| "quota overflow")?;
        let quota = VfsResourceQuota {
            max_open_fds,
            max_overlay_bytes,
            max_single_file_bytes,
            max_overlay_entries,
        };
        let overlay_bytes_used = get_u64(&mut pos)?;
        let next_ino = get_u64(&mut pos)?;
        let next_ofd_id = get_u64(&mut pos)?;
        let stdout_buf = get_bytes(&mut pos)?;
        let stderr_buf = get_bytes(&mut pos)?;

        let ino_cnt = usize::try_from(get_u32(&mut pos)?).map_err(|_| "ino_cnt overflow")?;
        if ino_cnt > 1_048_576 {
            return Err("CowOverlayVfs inode count exceeds safety cap".to_string());
        }
        let mut inodes = BTreeMap::new();
        for _ in 0..ino_cnt {
            let ino = get_u64(&mut pos)?;
            let nlink = get_u32(&mut pos)?;
            let open_refcount = get_u32(&mut pos)?;
            let dirty_overlay = get_u8(&mut pos)? != 0;
            let mtime_ns = get_u64(&mut pos)?;
            let storage_tag = get_u8(&mut pos)?;
            let data = match storage_tag {
                0 => {
                    let bp = get_str(&mut pos)?;
                    base.files
                        .get(&bp)
                        .cloned()
                        .unwrap_or_else(|| Arc::new(Vec::new()))
                }
                1 => Arc::new(get_bytes(&mut pos)?),
                other => return Err(format!("invalid VFS inode storage tag {other}")),
            };
            inodes.insert(
                ino,
                VfsFileInode {
                    ino,
                    data,
                    nlink,
                    open_refcount,
                    dirty_overlay,
                    mtime_ns,
                },
            );
        }

        let ent_cnt = usize::try_from(get_u32(&mut pos)?).map_err(|_| "ent_cnt overflow")?;
        if ent_cnt > 1_048_576 {
            return Err("CowOverlayVfs entry count exceeds safety cap".to_string());
        }
        let mut entries = BTreeMap::new();
        for _ in 0..ent_cnt {
            let path = get_str(&mut pos)?;
            let entry = match get_u8(&mut pos)? {
                1 => VfsNamespaceEntry::File(get_u64(&mut pos)?),
                2 => VfsNamespaceEntry::Dir {
                    ino: get_u64(&mut pos)?,
                    mtime_ns: get_u64(&mut pos)?,
                },
                3 => {
                    let ino = get_u64(&mut pos)?;
                    let target = get_str(&mut pos)?;
                    let mtime_ns = get_u64(&mut pos)?;
                    VfsNamespaceEntry::Symlink {
                        ino,
                        target,
                        mtime_ns,
                    }
                }
                4 => VfsNamespaceEntry::Tombstone,
                other => return Err(format!("invalid VfsNamespaceEntry tag {other}")),
            };
            entries.insert(path, entry);
        }

        let ofd_cnt = usize::try_from(get_u32(&mut pos)?).map_err(|_| "ofd_cnt overflow")?;
        if ofd_cnt > 1_048_576 {
            return Err("CowOverlayVfs open_files count exceeds safety cap".to_string());
        }
        let mut open_files = BTreeMap::new();
        for _ in 0..ofd_cnt {
            let id = get_u64(&mut pos)?;
            let target = match get_u8(&mut pos)? {
                0 => OpenFileTarget::Stdio(get_u8(&mut pos)?),
                1 => OpenFileTarget::Directory {
                    path: get_str(&mut pos)?,
                    ino: get_u64(&mut pos)?,
                },
                2 => OpenFileTarget::RegularFile {
                    inode_id: get_u64(&mut pos)?,
                    opened_path: get_str(&mut pos)?,
                },
                other => return Err(format!("invalid OpenFileTarget tag {other}")),
            };
            let access_mode = VfsAccessMode::from_tag(get_u8(&mut pos)?)?;
            let status_flags = get_u16(&mut pos)?;
            let offset = get_u64(&mut pos)?;
            let advisory_lock = VfsAdvisoryLock::from_tag(get_u8(&mut pos)?)?;
            let fd_refcount = get_u32(&mut pos)?;
            open_files.insert(
                id,
                VfsOpenFileDescription {
                    id,
                    target,
                    access_mode,
                    status_flags,
                    offset,
                    advisory_lock,
                    fd_refcount,
                },
            );
        }

        let fd_cnt = usize::try_from(get_u32(&mut pos)?).map_err(|_| "fd_cnt overflow")?;
        if fd_cnt > 1_048_576 {
            return Err("CowOverlayVfs fds count exceeds safety cap".to_string());
        }
        let mut fds = BTreeMap::new();
        for _ in 0..fd_cnt {
            let fd = get_i32(&mut pos)?;
            let ofd_id = get_u64(&mut pos)?;
            if !open_files.contains_key(&ofd_id) {
                return Err(format!("decoded FD {fd} references missing ofd_id {ofd_id}"));
            }
            let fl_bits = get_u8(&mut pos)?;
            let cloexec = (fl_bits & 1) != 0;
            let ephemeral = (fl_bits & 2) != 0;
            let rights_base = get_u64(&mut pos)?;
            let rights_inheriting = get_u64(&mut pos)?;
            fds.insert(
                fd,
                VfsFdEntry {
                    ofd_id,
                    cloexec,
                    ephemeral,
                    rights_base,
                    rights_inheriting,
                },
            );
        }

        if pos != bytes.len() {
            return Err(format!(
                "CowOverlayVfs stream has {} unexpected trailing bytes",
                bytes.len() - pos
            ));
        }

        let decoded = Self {
            base,
            quota,
            overlay_bytes_used,
            next_ino,
            next_ofd_id,
            entries,
            inodes,
            open_files,
            fds,
            stdout_buf,
            stderr_buf,
            zero_on_drop: false,
        };
        let actual_bytes = decoded.recompute_overlay_bytes();
        if actual_bytes != decoded.overlay_bytes_used {
            return Err(format!(
                "CowOverlayVfs overlay_bytes_used mismatch: header={}, actual={actual_bytes}",
                decoded.overlay_bytes_used
            ));
        }
        Ok(decoded)
    }
}

// ============================================================================
// CHK-25: Time-Travel WorldStateDiff Inspector
// ============================================================================

/// Summary of `4 KiB` linear-memory differences between two [`WorldSlot`] snapshots (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryStateDiff {
    /// Committed WebAssembly [`Pages`] in `slot_a`.
    pub used_pages_before: Pages,
    /// Committed WebAssembly [`Pages`] in `slot_b`.
    pub used_pages_after: Pages,
    /// Sub-page diff granularity (`4,096` bytes).
    pub chunk_size_bytes: usize,
    /// Number of `4 KiB` sub-pages whose contents changed to non-zero bytes in `slot_b`.
    pub dirty_4k_chunks: usize,
    /// Number of `4 KiB` sub-pages that were non-zero in `slot_a` and became all-zero in `slot_b`.
    pub zeroed_4k_chunks: usize,
    /// Total changed bytes across dirty and zeroed `4 KiB` sub-pages.
    pub total_changed_bytes: usize,
    /// First `<= 32` changed `4 KiB` chunk indices (for compact human/JSON inspection).
    pub sample_changed_chunk_indices: Vec<u32>,
}

/// Difference in a single WebAssembly mutable global between two [`WorldSlot`]s (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalValueDiff {
    /// Instance ordinal in `[main, side_1, ..., side_k]`.
    pub instance_ordinal: usize,
    /// Module global index.
    pub global_index: u32,
    /// Formatted WebAssembly value type (`i32`, `i64`, `f32`, `f64`, `v128`).
    pub value_type: String,
    /// Raw 128-bit little-endian value in `slot_a`.
    pub before_raw: u128,
    /// Raw 128-bit little-endian value in `slot_b`.
    pub after_raw: u128,
}

/// Difference in a shared `funcref` [`crate::Table`] between two [`WorldSlot`]s (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionTableDiff {
    /// Table ordinal in `InstanceGroupSnapshot::tables()`.
    pub table_ordinal: usize,
    /// Runtime table size in `slot_a`.
    pub size_before: u32,
    /// Runtime table size in `slot_b`.
    pub size_after: u32,
    /// Number of non-null `funcref` bindings that were added, removed, or re-targeted.
    pub changed_funcref_slots: usize,
}

/// File creation or modification entry inside [`VfsStateDiff`] (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VfsFileDiffEntry {
    /// Normalized virtual path (`"/world/corp.db"`, `"/world/corp.db-wal"`, ...).
    pub path: String,
    /// Byte length in `vfs_a` (`None` if newly created in `vfs_b`).
    pub size_before: Option<u64>,
    /// Byte length in `vfs_b`.
    pub size_after: u64,
    /// Hex-encoded 256-bit `BLAKE3` digest in `vfs_a` (`None` if newly created).
    pub blake3_before: Option<String>,
    /// Hex-encoded 256-bit `BLAKE3` digest in `vfs_b`.
    pub blake3_after: String,
}

/// Open file descriptor change entry inside [`VfsStateDiff`] (`CHK-06` / `CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VfsFdDiffEntry {
    /// Guest file descriptor number.
    pub fd: i32,
    /// Change classification (`"opened"`, `"closed"`, or `"modified"`).
    pub change: String,
    /// Path in `vfs_a` (if open).
    pub path_before: Option<String>,
    /// Path in `vfs_b` (if open).
    pub path_after: Option<String>,
    /// Shared offset in `vfs_a` (if open).
    pub offset_before: Option<u64>,
    /// Shared offset in `vfs_b` (if open).
    pub offset_after: Option<u64>,
    /// Status flags in `vfs_a` (if open).
    pub flags_before: Option<u16>,
    /// Status flags in `vfs_b` (if open).
    pub flags_after: Option<u16>,
    /// Whether the backing regular file is unlinked-while-open (`nlink == 0`) in `vfs_b`.
    pub unlinked_after: bool,
}

/// Virtual filesystem and POSIX descriptor differences between two worlds (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VfsStateDiff {
    /// Accounted dirty overlay bytes in `vfs_a`.
    pub overlay_bytes_before: u64,
    /// Accounted dirty overlay bytes in `vfs_b`.
    pub overlay_bytes_after: u64,
    /// Count of `nlink == 0` anonymous open inodes in `vfs_a`.
    pub anonymous_inodes_before: usize,
    /// Count of `nlink == 0` anonymous open inodes in `vfs_b`.
    pub anonymous_inodes_after: usize,
    /// Regular files newly created in `vfs_b`.
    pub created_files: Vec<VfsFileDiffEntry>,
    /// Existing regular files whose byte contents changed between `vfs_a` and `vfs_b`.
    pub modified_files: Vec<VfsFileDiffEntry>,
    /// Regular files deleted (or unlinked) in `vfs_b`.
    pub deleted_files: Vec<String>,
    /// Directories created in `vfs_b`.
    pub created_dirs: Vec<String>,
    /// Directories removed in `vfs_b`.
    pub deleted_dirs: Vec<String>,
    /// Open file descriptor table deltas (`opened`, `closed`, `modified`).
    pub open_fd_changes: Vec<VfsFdDiffEntry>,
}

/// Structured time-travel diff across linear memory, multi-instance Wasm globals, symbolic
/// `funcref` tables, Copy-on-Write VFS files, and open file descriptors (`CHK-25`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldStateDiff {
    /// Number of loaded Wasm instances (`1 + k`) in `slot_a`.
    pub instances_before: usize,
    /// Number of loaded Wasm instances (`1 + k`) in `slot_b`.
    pub instances_after: usize,
    /// `4 KiB` sub-page linear memory diff summary.
    pub memory: MemoryStateDiff,
    /// Changed mutable globals across shared instance ordinals.
    pub changed_globals: Vec<GlobalValueDiff>,
    /// Shared `funcref` table size and binding diffs.
    pub tables: Vec<FunctionTableDiff>,
    /// Optional VFS overlay and open FD diff when [`CowOverlayVfs`] states are supplied.
    pub vfs: Option<VfsStateDiff>,
}

impl WorldStateDiff {
    /// Returns `true` when linear memory, instance count, globals, tables, and VFS/FD state are
    /// completely identical between the two worlds.
    pub fn is_identical(&self) -> bool {
        self.instances_before == self.instances_after
            && self.memory.used_pages_before == self.memory.used_pages_after
            && self.memory.dirty_4k_chunks == 0
            && self.memory.zeroed_4k_chunks == 0
            && self.changed_globals.is_empty()
            && self
                .tables
                .iter()
                .all(|t| t.size_before == t.size_after && t.changed_funcref_slots == 0)
            && self.vfs.as_ref().is_none_or(|v| {
                v.created_files.is_empty()
                    && v.modified_files.is_empty()
                    && v.deleted_files.is_empty()
                    && v.created_dirs.is_empty()
                    && v.deleted_dirs.is_empty()
                    && v.open_fd_changes.is_empty()
                    && v.anonymous_inodes_before == v.anonymous_inodes_after
            })
    }

    /// Serializes this [`WorldStateDiff`] to formatted, dependency-free JSON (`CHK-25`).
    pub fn to_json_pretty(&self) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('"');
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_control() => {
                        out.push_str(&format!("\\u{:04x}", u32::from(c)));
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        fn opt_str(v: &Option<String>) -> String {
            match v {
                Some(s) => esc(s),
                None => "null".to_string(),
            }
        }
        fn opt_u64(v: Option<u64>) -> String {
            match v {
                Some(x) => x.to_string(),
                None => "null".to_string(),
            }
        }
        fn opt_u16(v: Option<u16>) -> String {
            match v {
                Some(x) => x.to_string(),
                None => "null".to_string(),
            }
        }

        let sample_idxs: Vec<String> = self
            .memory
            .sample_changed_chunk_indices
            .iter()
            .map(|i| i.to_string())
            .collect();
        let globals_json: Vec<String> = self
            .changed_globals
            .iter()
            .map(|g| {
                format!(
                    "    {{\"instance_ordinal\": {}, \"global_index\": {}, \"type\": {}, \"before_hex\": \"0x{:x}\", \"after_hex\": \"0x{:x}\"}}",
                    g.instance_ordinal,
                    g.global_index,
                    esc(&g.value_type),
                    g.before_raw,
                    g.after_raw
                )
            })
            .collect();
        let tables_json: Vec<String> = self
            .tables
            .iter()
            .map(|t| {
                format!(
                    "    {{\"table_ordinal\": {}, \"size_before\": {}, \"size_after\": {}, \"changed_funcref_slots\": {}}}",
                    t.table_ordinal, t.size_before, t.size_after, t.changed_funcref_slots
                )
            })
            .collect();

        let vfs_json = if let Some(ref v) = self.vfs {
            let created_f: Vec<String> = v
                .created_files
                .iter()
                .map(|f| {
                    format!(
                        "      {{\"path\": {}, \"size_after\": {}, \"blake3_after\": {}}}",
                        esc(&f.path),
                        f.size_after,
                        esc(&f.blake3_after)
                    )
                })
                .collect();
            let modified_f: Vec<String> = v
                .modified_files
                .iter()
                .map(|f| {
                    format!(
                        "      {{\"path\": {}, \"size_before\": {}, \"size_after\": {}, \"blake3_before\": {}, \"blake3_after\": {}}}",
                        esc(&f.path),
                        opt_u64(f.size_before),
                        f.size_after,
                        opt_str(&f.blake3_before),
                        esc(&f.blake3_after)
                    )
                })
                .collect();
            let deleted_f: Vec<String> = v.deleted_files.iter().map(|p| esc(p)).collect();
            let created_d: Vec<String> = v.created_dirs.iter().map(|p| esc(p)).collect();
            let deleted_d: Vec<String> = v.deleted_dirs.iter().map(|p| esc(p)).collect();
            let fd_c: Vec<String> = v
                .open_fd_changes
                .iter()
                .map(|d| {
                    format!(
                        "      {{\"fd\": {}, \"change\": {}, \"path_before\": {}, \"path_after\": {}, \"offset_before\": {}, \"offset_after\": {}, \"flags_before\": {}, \"flags_after\": {}, \"unlinked_after\": {}}}",
                        d.fd,
                        esc(&d.change),
                        opt_str(&d.path_before),
                        opt_str(&d.path_after),
                        opt_u64(d.offset_before),
                        opt_u64(d.offset_after),
                        opt_u16(d.flags_before),
                        opt_u16(d.flags_after),
                        d.unlinked_after
                    )
                })
                .collect();
            format!(
                "{{\n    \"overlay_bytes_before\": {},\n    \"overlay_bytes_after\": {},\n    \"anonymous_inodes_before\": {},\n    \"anonymous_inodes_after\": {},\n    \"created_files\": [\n{}\n    ],\n    \"modified_files\": [\n{}\n    ],\n    \"deleted_files\": [{}],\n    \"created_dirs\": [{}],\n    \"deleted_dirs\": [{}],\n    \"open_fd_changes\": [\n{}\n    ]\n  }}",
                v.overlay_bytes_before,
                v.overlay_bytes_after,
                v.anonymous_inodes_before,
                v.anonymous_inodes_after,
                created_f.join(",\n"),
                modified_f.join(",\n"),
                deleted_f.join(", "),
                created_d.join(", "),
                deleted_d.join(", "),
                fd_c.join(",\n")
            )
        } else {
            "null".to_string()
        };

        format!(
            "{{\n  \"identical\": {},\n  \"instances_before\": {},\n  \"instances_after\": {},\n  \"memory\": {{\n    \"used_pages_before\": {},\n    \"used_pages_after\": {},\n    \"chunk_size_bytes\": {},\n    \"dirty_4k_chunks\": {},\n    \"zeroed_4k_chunks\": {},\n    \"total_changed_bytes\": {},\n    \"sample_changed_chunk_indices\": [{}]\n  }},\n  \"changed_globals\": [\n{}\n  ],\n  \"tables\": [\n{}\n  ],\n  \"vfs\": {}\n}}",
            self.is_identical(),
            self.instances_before,
            self.instances_after,
            self.memory.used_pages_before.pages(),
            self.memory.used_pages_after.pages(),
            self.memory.chunk_size_bytes,
            self.memory.dirty_4k_chunks,
            self.memory.zeroed_4k_chunks,
            self.memory.total_changed_bytes,
            sample_idxs.join(", "),
            globals_json.join(",\n"),
            tables_json.join(",\n"),
            vfs_json
        )
    }
}

fn hex_blake3(data: &[u8]) -> String {
    blake3::hash(data)
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn is_zero_chunk(chunk: &[u8]) -> bool {
    for word in chunk.chunks_exact(32) {
        let w0 = u64::from_ne_bytes([
            word[0], word[1], word[2], word[3], word[4], word[5], word[6], word[7],
        ]);
        let w1 = u64::from_ne_bytes([
            word[8], word[9], word[10], word[11], word[12], word[13], word[14], word[15],
        ]);
        let w2 = u64::from_ne_bytes([
            word[16], word[17], word[18], word[19], word[20], word[21], word[22], word[23],
        ]);
        let w3 = u64::from_ne_bytes([
            word[24], word[25], word[26], word[27], word[28], word[29], word[30], word[31],
        ]);
        if (w0 | w1 | w2 | w3) != 0 {
            return false;
        }
    }
    chunk.chunks_exact(32).remainder().iter().all(|&b| b == 0)
}

/// Computes a structured [`WorldStateDiff`] (`CHK-25`) between `slot_a` and `slot_b` alongside
/// optional [`CowOverlayVfs`] states `(vfs_a, vfs_b)`.
pub fn diff_world_slots<C>(
    slot_a: &WorldSlot<C>,
    slot_b: &WorldSlot<C>,
    vfs_a: Option<&CowOverlayVfs>,
    vfs_b: Option<&CowOverlayVfs>,
) -> WorldStateDiff {
    // 1. Linear memory 4 KiB chunk diff
    let mem_a = slot_a.memory().as_slice();
    let mem_b = slot_b.memory().as_slice();
    let chunks_a = mem_a.len() / CHECKPOINT_CHUNK_SIZE;
    let chunks_b = mem_b.len() / CHECKPOINT_CHUNK_SIZE;
    let max_chunks = chunks_a.max(chunks_b);

    let mut dirty_4k_chunks = 0usize;
    let mut zeroed_4k_chunks = 0usize;
    let mut sample_changed_chunk_indices = Vec::new();

    for idx in 0..max_chunks {
        let off = idx * CHECKPOINT_CHUNK_SIZE;
        let ca = if idx < chunks_a {
            Some(&mem_a[off..off + CHECKPOINT_CHUNK_SIZE])
        } else {
            None
        };
        let cb = if idx < chunks_b {
            Some(&mem_b[off..off + CHECKPOINT_CHUNK_SIZE])
        } else {
            None
        };
        let changed = match (ca, cb) {
            (Some(a), Some(b)) => {
                if a == b {
                    false
                } else {
                    if is_zero_chunk(b) {
                        zeroed_4k_chunks += 1;
                    } else {
                        dirty_4k_chunks += 1;
                    }
                    true
                }
            }
            (None, Some(b)) => {
                if is_zero_chunk(b) {
                    false
                } else {
                    dirty_4k_chunks += 1;
                    true
                }
            }
            (Some(a), None) => {
                if is_zero_chunk(a) {
                    false
                } else {
                    zeroed_4k_chunks += 1;
                    true
                }
            }
            (None, None) => false,
        };
        if changed
            && sample_changed_chunk_indices.len() < 32
            && let Ok(u) = u32::try_from(idx)
        {
            sample_changed_chunk_indices.push(u);
        }
    }

    // 2. Per-instance mutable globals diff
    let globals_a = slot_a.group().instance_globals();
    let globals_b = slot_b.group().instance_globals();
    let shared_inst = globals_a.len().min(globals_b.len());
    let mut changed_globals = Vec::new();
    for ord in 0..shared_inst {
        let ea = globals_a[ord].entries();
        let eb = globals_b[ord].entries();
        let mut ia = 0usize;
        let mut ib = 0usize;
        while ia < ea.len() && ib < eb.len() {
            let (g_a, ty_a, val_a) = ea[ia];
            let (g_b, _ty_b, val_b) = eb[ib];
            if g_a == g_b {
                if val_a != val_b {
                    changed_globals.push(GlobalValueDiff {
                        instance_ordinal: ord,
                        global_index: g_a,
                        value_type: ty_a.to_string(),
                        before_raw: val_a,
                        after_raw: val_b,
                    });
                }
                ia += 1;
                ib += 1;
            } else if g_a < g_b {
                ia += 1;
            } else {
                ib += 1;
            }
        }
    }

    // 3. Shared `funcref` tables diff
    let tbls_a = slot_a.group().tables();
    let tbls_b = slot_b.group().tables();
    let max_tbls = tbls_a.len().max(tbls_b.len());
    let mut tables = Vec::with_capacity(max_tbls);
    for t_ord in 0..max_tbls {
        let ta = tbls_a.get(t_ord);
        let tb = tbls_b.get(t_ord);
        let size_before = ta.map(|t| t.table_size()).unwrap_or(0);
        let size_after = tb.map(|t| t.table_size()).unwrap_or(0);
        let entries_a = ta.map(|t| t.entries()).unwrap_or(&[]);
        let entries_b = tb.map(|t| t.entries()).unwrap_or(&[]);
        let mut ia = 0usize;
        let mut ib = 0usize;
        let mut changed_slots = 0usize;
        while ia < entries_a.len() && ib < entries_b.len() {
            let ea = entries_a[ia];
            let eb = entries_b[ib];
            if ea.slot_index == eb.slot_index {
                if ea.target != eb.target {
                    changed_slots += 1;
                }
                ia += 1;
                ib += 1;
            } else if ea.slot_index < eb.slot_index {
                changed_slots += 1;
                ia += 1;
            } else {
                changed_slots += 1;
                ib += 1;
            }
        }
        changed_slots += (entries_a.len() - ia) + (entries_b.len() - ib);
        tables.push(FunctionTableDiff {
            table_ordinal: t_ord,
            size_before,
            size_after,
            changed_funcref_slots: changed_slots,
        });
    }

    // 4. Optional Copy-on-Write VFS & Open FD diff
    let vfs = if let (Some(va), Some(vb)) = (vfs_a, vfs_b) {
        Some(diff_cow_vfs(va, vb))
    } else {
        None
    };

    WorldStateDiff {
        instances_before: slot_a.instance_count(),
        instances_after: slot_b.instance_count(),
        memory: MemoryStateDiff {
            used_pages_before: slot_a.used_pages(),
            used_pages_after: slot_b.used_pages(),
            chunk_size_bytes: CHECKPOINT_CHUNK_SIZE,
            dirty_4k_chunks,
            zeroed_4k_chunks,
            total_changed_bytes: (dirty_4k_chunks + zeroed_4k_chunks) * CHECKPOINT_CHUNK_SIZE,
            sample_changed_chunk_indices,
        },
        changed_globals,
        tables,
        vfs,
    }
}

/// Computes a [`VfsStateDiff`] directly between two [`CowOverlayVfs`] instances (`CHK-25`).
pub fn diff_cow_vfs(va: &CowOverlayVfs, vb: &CowOverlayVfs) -> VfsStateDiff {
    let mut cand_paths: BTreeSet<&str> = BTreeSet::new();
    for p in va.entries.keys() {
        cand_paths.insert(p.as_str());
    }
    for p in vb.entries.keys() {
        cand_paths.insert(p.as_str());
    }

    let mut created_files = Vec::new();
    let mut modified_files = Vec::new();
    let mut deleted_files = Vec::new();
    let mut created_dirs = Vec::new();
    let mut deleted_dirs = Vec::new();

    for path in cand_paths {
        let dir_a = va.is_dir(path);
        let dir_b = vb.is_dir(path);
        if !dir_a && dir_b {
            created_dirs.push(path.to_string());
        } else if dir_a && !dir_b {
            deleted_dirs.push(path.to_string());
        }

        let file_a = va.get_file(path);
        let file_b = vb.get_file(path);
        match (file_a, file_b) {
            (None, Some(fb)) => {
                created_files.push(VfsFileDiffEntry {
                    path: path.to_string(),
                    size_before: None,
                    size_after: u64::try_from(fb.len()).unwrap_or(u64::MAX),
                    blake3_before: None,
                    blake3_after: hex_blake3(&fb),
                });
            }
            (Some(_), None) => {
                deleted_files.push(path.to_string());
            }
            (Some(fa), Some(fb)) => {
                // `O(1)` fast-path when both worlds share the same immutable CoW `Arc<Vec<u8>>`!
                if !Arc::ptr_eq(&fa, &fb) && *fa != *fb {
                    modified_files.push(VfsFileDiffEntry {
                        path: path.to_string(),
                        size_before: Some(u64::try_from(fa.len()).unwrap_or(u64::MAX)),
                        size_after: u64::try_from(fb.len()).unwrap_or(u64::MAX),
                        blake3_before: Some(hex_blake3(&fa)),
                        blake3_after: hex_blake3(&fb),
                    });
                }
            }
            (None, None) => {}
        }
    }

    let fds_a: BTreeMap<i32, VfsOpenFdSnapshot> = va
        .open_fds_snapshot()
        .into_iter()
        .map(|s| (s.fd, s))
        .collect();
    let fds_b: BTreeMap<i32, VfsOpenFdSnapshot> = vb
        .open_fds_snapshot()
        .into_iter()
        .map(|s| (s.fd, s))
        .collect();
    let all_fds: BTreeSet<i32> = fds_a.keys().chain(fds_b.keys()).copied().collect();
    let mut open_fd_changes = Vec::new();

    for fd in all_fds {
        match (fds_a.get(&fd), fds_b.get(&fd)) {
            (None, Some(sb)) => {
                open_fd_changes.push(VfsFdDiffEntry {
                    fd,
                    change: "opened".to_string(),
                    path_before: None,
                    path_after: Some(sb.path.clone()),
                    offset_before: None,
                    offset_after: Some(sb.offset),
                    flags_before: None,
                    flags_after: Some(sb.status_flags),
                    unlinked_after: sb.is_unlinked,
                });
            }
            (Some(sa), None) => {
                open_fd_changes.push(VfsFdDiffEntry {
                    fd,
                    change: "closed".to_string(),
                    path_before: Some(sa.path.clone()),
                    path_after: None,
                    offset_before: Some(sa.offset),
                    offset_after: None,
                    flags_before: Some(sa.status_flags),
                    flags_after: None,
                    unlinked_after: false,
                });
            }
            (Some(sa), Some(sb)) => {
                if sa.path != sb.path
                    || sa.offset != sb.offset
                    || sa.status_flags != sb.status_flags
                    || sa.is_unlinked != sb.is_unlinked
                    || sa.access_mode != sb.access_mode
                    || sa.advisory_lock != sb.advisory_lock
                {
                    open_fd_changes.push(VfsFdDiffEntry {
                        fd,
                        change: "modified".to_string(),
                        path_before: Some(sa.path.clone()),
                        path_after: Some(sb.path.clone()),
                        offset_before: Some(sa.offset),
                        offset_after: Some(sb.offset),
                        flags_before: Some(sa.status_flags),
                        flags_after: Some(sb.status_flags),
                        unlinked_after: sb.is_unlinked,
                    });
                }
            }
            (None, None) => {}
        }
    }

    VfsStateDiff {
        overlay_bytes_before: va.overlay_bytes_used(),
        overlay_bytes_after: vb.overlay_bytes_used(),
        anonymous_inodes_before: va.anonymous_inode_count(),
        anonymous_inodes_after: vb.anonymous_inode_count(),
        created_files,
        modified_files,
        deleted_files,
        created_dirs,
        deleted_dirs,
        open_fd_changes,
    }
}
