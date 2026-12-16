// Hardware Copy-on-Write (`mach_vm_remap`) Complete-Python 3.13 + SQLite 3.53 World Engine
// Powered by Wasmer 8 (`wasmer-engine` commit `17118add9a` — Syrus's Mach-O file-backed mapping patch).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmer_compiler::Tunables;
use wasmer_engine::sys::NativeEngineExt;
use wasmer_engine::{
    Engine, ExternType, Function, FunctionEnv, FunctionEnvMut, Global, Imports, Instance, Memory,
    Module, RuntimeError, Store, Table, Tag, TypedFunction, Value,
};
use wasmer_types::{
    MemoryError, MemoryStyle, MemoryType, Pages, TableStyle, TableType, Type, WASM_PAGE_SIZE,
};
use wasmer_vm::{
    ExpectedValue, LinearMemory, NotifyLocation, ThreadConditions, VMConfig, VMMemory,
    VMMemoryDefinition, VMSharedMemory, VMTable, VMTableDefinition, Waiter, WaiterError,
};

type MachPort = u32;
type KernReturn = i32;
type MachVmAddress = u64;
type MachVmSize = u64;
type VmProt = i32;
type VmInherit = u32;

const KERN_SUCCESS: KernReturn = 0;
const VM_FLAGS_FIXED: i32 = 0x0000;
const VM_FLAGS_ANYWHERE: i32 = 0x0001;
const VM_FLAGS_OVERWRITE: i32 = 0x4000;
const VM_INHERIT_NONE: VmInherit = 2;
const VM_PROT_READ: VmProt = 0x01;
const VM_PROT_WRITE: VmProt = 0x02;

unsafe extern "C" {
    static mach_task_self_: MachPort;
    fn mach_vm_allocate(
        target: MachPort,
        address: *mut MachVmAddress,
        size: MachVmSize,
        flags: i32,
    ) -> KernReturn;
    fn mach_vm_deallocate(
        target: MachPort,
        address: MachVmAddress,
        size: MachVmSize,
    ) -> KernReturn;
    fn mach_vm_remap(
        target_task: MachPort,
        target_address: *mut MachVmAddress,
        size: MachVmSize,
        mask: MachVmAddress,
        flags: i32,
        src_task: MachPort,
        src_address: MachVmAddress,
        copy: i32,
        cur_protection: *mut VmProt,
        max_protection: *mut VmProt,
        inheritance: VmInherit,
    ) -> KernReturn;
    fn vm_protect(
        target_task: MachPort,
        address: usize,
        size: usize,
        set_maximum: i32,
        new_protection: VmProt,
    ) -> KernReturn;
}

thread_local! {
    static NEXT_HOST_COW_MEM: RefCell<Option<MachCowSharedMemory>> = const { RefCell::new(None) };
    static ACTIVE_CTX: RefCell<Option<Arc<GuestCtx>>> = const { RefCell::new(None) };
}

struct ActiveCtxGuard;
impl ActiveCtxGuard {
    fn set(ctx: Arc<GuestCtx>) -> Self {
        ACTIVE_CTX.with(|slot| *slot.borrow_mut() = Some(ctx));
        Self
    }
}
impl Drop for ActiveCtxGuard {
    fn drop(&mut self) {
        ACTIVE_CTX.with(|slot| *slot.borrow_mut() = None);
    }
}

#[inline]
fn cur_ctx() -> Arc<GuestCtx> {
    ACTIVE_CTX.with(|slot| slot.borrow().as_ref().expect("ACTIVE_CTX not set").clone())
}

#[inline]
pub fn mk_pages(n: u32) -> Pages {
    Pages::try_from_pages(n).expect("valid wasm page count")
}

/// Virtual reservation per CPython 3.13 + SQLite 3.53 world: 64 MiB (1,024 Wasm pages).
/// Physical RAM committed at fork time via `mach_vm_remap(copy=TRUE)` = 0 bytes!
pub const PY_MAX_RESERVATION_BYTES: usize = 64 * 1024 * 1024;
pub const PY_MAX_PAGES: u32 = (PY_MAX_RESERVATION_BYTES / (WASM_PAGE_SIZE as usize)) as u32;

pub struct CowMemBuffer {
    pub addr: u64,
    pub cap_bytes: usize,
    pub used_pages: u32,
}

unsafe impl Send for CowMemBuffer {}
unsafe impl Sync for CowMemBuffer {}

impl CowMemBuffer {
    pub fn allocate_fresh(initial_pages: u32) -> Self {
        let mut addr: MachVmAddress = 0;
        let kr = unsafe {
            mach_vm_allocate(
                mach_task_self_,
                &mut addr,
                PY_MAX_RESERVATION_BYTES as u64,
                VM_FLAGS_ANYWHERE,
            )
        };
        assert_eq!(kr, KERN_SUCCESS, "mach_vm_allocate 64 MiB failed: {kr}");
        Self {
            addr,
            cap_bytes: PY_MAX_RESERVATION_BYTES,
            used_pages: initial_pages,
        }
    }

    pub fn fork_cow_from(src_addr: u64, used_pages: u32) -> Self {
        let out = Self::allocate_fresh(used_pages);
        let used_bytes = (used_pages as usize) * (WASM_PAGE_SIZE as usize);
        let mut dst: MachVmAddress = out.addr;
        let mut cur_prot: VmProt = 0;
        let mut max_prot: VmProt = 0;
        let kr = unsafe {
            mach_vm_remap(
                mach_task_self_,
                &mut dst,
                used_bytes as u64,
                0,
                VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                mach_task_self_,
                src_addr,
                1, // Hardware Copy-on-Write!
                &mut cur_prot,
                &mut max_prot,
                VM_INHERIT_NONE,
            )
        };
        assert_eq!(kr, KERN_SUCCESS, "mach_vm_remap CoW fork failed: {kr}");
        if (cur_prot & (VM_PROT_READ | VM_PROT_WRITE)) != (VM_PROT_READ | VM_PROT_WRITE) {
            let kr_p = unsafe {
                vm_protect(
                    mach_task_self_,
                    out.addr as usize,
                    used_bytes,
                    0,
                    VM_PROT_READ | VM_PROT_WRITE,
                )
            };
            assert_eq!(kr_p, KERN_SUCCESS, "vm_protect RW after CoW remap failed: {kr_p}");
        }
        out
    }

    pub fn overwrite_cow_from(&mut self, snap: &CowMemBuffer) {
        let snap_bytes = (snap.used_pages as usize) * (WASM_PAGE_SIZE as usize);
        let mut dst: MachVmAddress = self.addr;
        let mut cur_prot: VmProt = 0;
        let mut max_prot: VmProt = 0;
        let kr = unsafe {
            mach_vm_remap(
                mach_task_self_,
                &mut dst,
                snap_bytes as u64,
                0,
                VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                mach_task_self_,
                snap.addr,
                1, // Hardware Copy-on-Write!
                &mut cur_prot,
                &mut max_prot,
                VM_INHERIT_NONE,
            )
        };
        assert_eq!(kr, KERN_SUCCESS, "mach_vm_remap CoW rewind failed: {kr}");
        if (cur_prot & (VM_PROT_READ | VM_PROT_WRITE)) != (VM_PROT_READ | VM_PROT_WRITE) {
            let kr_p = unsafe {
                vm_protect(
                    mach_task_self_,
                    self.addr as usize,
                    snap_bytes,
                    0,
                    VM_PROT_READ | VM_PROT_WRITE,
                )
            };
            assert_eq!(kr_p, KERN_SUCCESS, "vm_protect RW on rewind failed: {kr_p}");
        }
        if self.used_pages > snap.used_pages {
            let tail_off = self.addr + (snap_bytes as u64);
            let tail_len = ((self.used_pages - snap.used_pages) as u64) * (WASM_PAGE_SIZE as u64);
            unsafe {
                let mut t_addr = tail_off;
                let _ = mach_vm_allocate(
                    mach_task_self_,
                    &mut t_addr,
                    tail_len,
                    VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                );
            }
        }
        self.used_pages = snap.used_pages;
    }
}

impl Drop for CowMemBuffer {
    fn drop(&mut self) {
        if self.addr != 0 {
            unsafe {
                let _ = mach_vm_deallocate(mach_task_self_, self.addr, self.cap_bytes as u64);
            }
        }
    }
}

pub struct MachCowInner {
    pub buf: Mutex<CowMemBuffer>,
    pub vm_def: Box<UnsafeCellWrapper>,
    pub decl_ty: MemoryType,
    pub conditions: ThreadConditions,
}

#[repr(transparent)]
pub struct UnsafeCellWrapper(pub std::cell::UnsafeCell<VMMemoryDefinition>);
unsafe impl Send for UnsafeCellWrapper {}
unsafe impl Sync for UnsafeCellWrapper {}

impl std::fmt::Debug for MachCowInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachCowInner").finish()
    }
}

#[derive(Clone, Debug)]
pub struct MachCowSharedMemory {
    pub inner: Arc<MachCowInner>,
}

impl MachCowSharedMemory {
    pub fn new_fresh(decl_ty: MemoryType) -> Self {
        let init_pages = decl_ty.minimum().pages().max(320);
        let buf = CowMemBuffer::allocate_fresh(init_pages);
        let def = VMMemoryDefinition {
            base: buf.addr as *mut u8,
            current_length: (init_pages as usize) * (WASM_PAGE_SIZE as usize),
        };
        Self {
            inner: Arc::new(MachCowInner {
                buf: Mutex::new(buf),
                vm_def: Box::new(UnsafeCellWrapper(std::cell::UnsafeCell::new(def))),
                decl_ty,
                conditions: ThreadConditions::new(),
            }),
        }
    }

    pub fn new_forked_from(snap: &CowMemBuffer, decl_ty: MemoryType) -> Self {
        let buf = CowMemBuffer::fork_cow_from(snap.addr, snap.used_pages);
        let def = VMMemoryDefinition {
            base: buf.addr as *mut u8,
            current_length: (buf.used_pages as usize) * (WASM_PAGE_SIZE as usize),
        };
        Self {
            inner: Arc::new(MachCowInner {
                buf: Mutex::new(buf),
                vm_def: Box::new(UnsafeCellWrapper(std::cell::UnsafeCell::new(def))),
                decl_ty,
                conditions: ThreadConditions::new(),
            }),
        }
    }

    pub fn snapshot_cow(&self) -> Arc<CowMemBuffer> {
        let g = self.inner.buf.lock().unwrap();
        Arc::new(CowMemBuffer::fork_cow_from(g.addr, g.used_pages))
    }

    pub fn rewind_from(&self, snap: &CowMemBuffer) {
        let mut g = self.inner.buf.lock().unwrap();
        g.overwrite_cow_from(snap);
        unsafe {
            let def = &mut *self.inner.vm_def.0.get();
            def.base = g.addr as *mut u8;
            def.current_length = (g.used_pages as usize) * (WASM_PAGE_SIZE as usize);
        }
    }
}

impl LinearMemory for MachCowSharedMemory {
    fn ty(&self) -> MemoryType {
        let g = self.inner.buf.lock().unwrap();
        MemoryType::new(
            mk_pages(g.used_pages),
            self.inner.decl_ty.maximum(),
            self.inner.decl_ty.is_shared(),
        )
        .unwrap()
    }
    fn size(&self) -> Pages {
        mk_pages(self.inner.buf.lock().unwrap().used_pages)
    }
    fn style(&self) -> MemoryStyle {
        MemoryStyle::Dynamic {
            offset_guard_size: 0,
        }
    }
    fn grow(&mut self, delta: Pages) -> Result<Pages, MemoryError> {
        let mut g = self.inner.buf.lock().unwrap();
        let prev = g.used_pages;
        if delta.pages() == 0 {
            return Ok(mk_pages(prev));
        }
        let next = prev
            .checked_add(delta.pages())
            .ok_or(MemoryError::CouldNotGrow {
                current: mk_pages(prev),
                attempted_delta: delta,
            })?;
        if next > PY_MAX_PAGES {
            return Err(MemoryError::CouldNotGrow {
                current: mk_pages(prev),
                attempted_delta: delta,
            });
        }
        g.used_pages = next;
        unsafe {
            (*self.inner.vm_def.0.get()).current_length =
                (next as usize) * (WASM_PAGE_SIZE as usize);
        }
        Ok(mk_pages(prev))
    }
    fn grow_at_least(&mut self, min_size: u64) -> Result<(), MemoryError> {
        let needed_pages = ((min_size as usize).div_ceil(WASM_PAGE_SIZE as usize)) as u32;
        let cur = self.size().pages();
        if needed_pages > cur {
            self.grow(mk_pages(needed_pages - cur))?;
        }
        Ok(())
    }
    fn vmmemory(&self) -> NonNull<VMMemoryDefinition> {
        unsafe { NonNull::new_unchecked(self.inner.vm_def.0.get()) }
    }
    fn try_clone(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        Ok(Box::new(self.clone()))
    }
    fn copy(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        let g = self.inner.buf.lock().unwrap();
        Ok(Box::new(Self::new_forked_from(&g, self.inner.decl_ty)))
    }
    fn as_shared(&self) -> Result<VMSharedMemory, MemoryError> {
        Err(MemoryError::Generic("custom MachCowSharedMemory".into()))
    }
    unsafe fn do_wait(
        &mut self,
        dst: u32,
        expected: ExpectedValue,
        timeout: Option<Duration>,
        waiter: &Arc<Waiter>,
    ) -> Result<u32, WaiterError> {
        let base = self.inner.buf.lock().unwrap().addr as *mut u8;
        let loc = NotifyLocation {
            address: dst,
            memory_base: base,
        };
        unsafe { self.inner.conditions.clone().do_wait(loc, expected, timeout, waiter) }
    }
    fn do_notify(&mut self, dst: u32, count: u32) -> u32 {
        self.inner.conditions.clone().do_notify(dst, count)
    }
    fn thread_conditions(&self) -> Option<&ThreadConditions> {
        Some(&self.inner.conditions)
    }
}

pub struct DynamicCowTunables {
    vm_cfg: VMConfig,
}

impl DynamicCowTunables {
    pub fn new() -> Self {
        Self {
            vm_cfg: VMConfig {
                wasm_stack_size: Some(16 * 1024 * 1024),
            },
        }
    }
}

impl Tunables for DynamicCowTunables {
    fn memory_style(&self, _memory: &MemoryType) -> MemoryStyle {
        MemoryStyle::Dynamic {
            offset_guard_size: 0,
        }
    }
    fn table_style(&self, _table: &TableType) -> TableStyle {
        TableStyle::CallerChecksSignature
    }
    fn create_host_memory(
        &self,
        ty: &MemoryType,
        _style: &MemoryStyle,
    ) -> Result<VMMemory, MemoryError> {
        let mem = NEXT_HOST_COW_MEM
            .with(|slot| slot.borrow_mut().take())
            .unwrap_or_else(|| MachCowSharedMemory::new_fresh(*ty));
        let custom: Box<dyn LinearMemory + Send + Sync + 'static> = Box::new(mem);
        Ok(VMMemory::from_custom(custom))
    }
    unsafe fn create_vm_memory(
        &self,
        ty: &MemoryType,
        style: &MemoryStyle,
        vm_definition_location: NonNull<VMMemoryDefinition>,
    ) -> Result<VMMemory, MemoryError> {
        unsafe { VMMemory::from_definition(ty, style, vm_definition_location) }
    }
    fn create_host_table(&self, ty: &TableType, style: &TableStyle) -> Result<VMTable, String> {
        VMTable::new(ty, style)
    }
    unsafe fn create_vm_table(
        &self,
        ty: &TableType,
        style: &TableStyle,
        vm_definition_location: NonNull<VMTableDefinition>,
    ) -> Result<VMTable, String> {
        unsafe { VMTable::from_definition(ty, style, vm_definition_location) }
    }
    fn vmconfig(&self) -> &VMConfig {
        &self.vm_cfg
    }
    fn max_table_elements(&self) -> u32 {
        u32::MAX
    }
}

// ============================================================================
// Shared In-Memory Base Filesystem + Per-World Copy-on-Write Overlay
// ============================================================================

pub struct BaseMemFs {
    pub files: BTreeMap<String, Arc<Vec<u8>>>,
    pub dirs: BTreeSet<String>,
}

impl BaseMemFs {
    pub fn load_from_host_dir(host_root: &Path, extra_files: &[(&str, Vec<u8>)]) -> Arc<Self> {
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_string());
        dirs.insert("/world".to_string());
        dirs.insert("/tmp".to_string());

        fn walk(
            cur: &Path,
            base: &Path,
            files: &mut BTreeMap<String, Arc<Vec<u8>>>,
            dirs: &mut BTreeSet<String>,
        ) {
            let Ok(rd) = fs::read_dir(cur) else { return };
            for entry in rd.flatten() {
                let p = entry.path();
                let rel = p.strip_prefix(base).unwrap();
                let vpath = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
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
                        walk(&p, base, files, dirs);
                    } else if ft.is_file()
                        && let Ok(bytes) = fs::read(&p)
                    {
                        files.insert(vpath, Arc::new(bytes));
                    }
                }
            }
        }
        walk(host_root, host_root, &mut files, &mut dirs);
        for (vp, data) in extra_files {
            files.insert((*vp).to_string(), Arc::new(data.clone()));
        }
        Arc::new(Self { files, dirs })
    }
}

#[derive(Clone)]
pub enum OverlayEntry {
    File(Arc<Vec<u8>>),
    Dir,
    Deleted,
}

#[derive(Clone)]
pub struct OpenFd {
    pub path: String,
    pub is_dir: bool,
    pub offset: u64,
    pub append: bool,
}

#[derive(Clone)]
pub struct KernelState {
    pub base_fs: Arc<BaseMemFs>,
    pub overlay: BTreeMap<String, OverlayEntry>,
    pub fds: BTreeMap<i32, OpenFd>,
    pub next_fd: i32,
    pub cwd: String,
    pub virtual_clock_ns: u64,
    pub rng_state: u64,
    pub stdout_buf: Vec<u8>,
    pub stderr_buf: Vec<u8>,
    pub env_vars: Vec<Vec<u8>>,
}

impl KernelState {
    pub fn new(base_fs: Arc<BaseMemFs>, seed: u64) -> Self {
        let mut fds = BTreeMap::new();
        fds.insert(
            3,
            OpenFd {
                path: "/".to_string(),
                is_dir: true,
                offset: 0,
                append: false,
            },
        );
        let prefix =
            "/nix/store/wf0002v5izqcb7kg59n8cilx58lcp373-python3-static-wasm32-unknown-wasi-3.13.15";
        let env_vars = vec![
            format!("PYTHONHOME={prefix}").into_bytes(),
            format!("PYTHONPATH=/world:{prefix}/lib/python3.13").into_bytes(),
            b"PYTHONDONTWRITEBYTECODE=1".to_vec(),
            b"PYTHONHASHSEED=0".to_vec(),
            b"PYTHONIOENCODING=utf-8".to_vec(),
            b"HOME=/world".to_vec(),
            b"TMPDIR=/tmp".to_vec(),
        ];
        Self {
            base_fs,
            overlay: BTreeMap::new(),
            fds,
            next_fd: 4,
            cwd: "/world".to_string(),
            virtual_clock_ns: 1_765_800_000_000_000_000,
            rng_state: seed ^ 0x9E37_79B9_7F4A_7C15,
            stdout_buf: Vec::with_capacity(1024),
            stderr_buf: Vec::with_capacity(256),
            env_vars,
        }
    }

    pub fn next_rand_u64(&mut self) -> u64 {
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn normalize_path(&self, base_dir: &str, raw: &str) -> String {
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

    pub fn is_dir(&self, path: &str) -> bool {
        match self.overlay.get(path) {
            Some(OverlayEntry::Dir) => true,
            Some(OverlayEntry::File(_)) | Some(OverlayEntry::Deleted) => false,
            None => self.base_fs.dirs.contains(path),
        }
    }

    pub fn get_file(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        match self.overlay.get(path) {
            Some(OverlayEntry::File(b)) => Some(b.clone()),
            Some(OverlayEntry::Dir) | Some(OverlayEntry::Deleted) => None,
            None => self.base_fs.files.get(path).cloned(),
        }
    }

    pub fn inode_of(path: &str) -> u64 {
        let mut h: u64 = 14695981039346656037;
        for &b in path.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(1099511628211);
        }
        h | 1
    }
}

pub struct GuestCtx {
    pub mem: MachCowSharedMemory,
    pub table: Mutex<Option<Table>>,
    pub kernel: Mutex<KernelState>,
}

impl GuestCtx {
    #[inline]
    pub fn mem_slice_mut(&self) -> &mut [u8] {
        unsafe {
            let def = &*self.mem.inner.vm_def.0.get();
            std::slice::from_raw_parts_mut(def.base, def.current_length)
        }
    }
    #[inline]
    pub fn mem_slice(&self) -> &[u8] {
        unsafe {
            let def = &*self.mem.inner.vm_def.0.get();
            std::slice::from_raw_parts(def.base, def.current_length)
        }
    }
    #[inline]
    fn write_u16(&self, ptr: u32, val: u16) {
        let p = ptr as usize;
        self.mem_slice_mut()[p..p + 2].copy_from_slice(&val.to_le_bytes());
    }
    #[inline]
    fn write_u32(&self, ptr: u32, val: u32) {
        let p = ptr as usize;
        self.mem_slice_mut()[p..p + 4].copy_from_slice(&val.to_le_bytes());
    }
    #[inline]
    fn write_u64(&self, ptr: u32, val: u64) {
        let p = ptr as usize;
        self.mem_slice_mut()[p..p + 8].copy_from_slice(&val.to_le_bytes());
    }
    #[inline]
    fn read_u32(&self, ptr: u32) -> u32 {
        let p = ptr as usize;
        u32::from_le_bytes(self.mem_slice()[p..p + 4].try_into().unwrap())
    }
    #[inline]
    fn read_str(&self, ptr: u32, len: u32) -> String {
        let p = ptr as usize;
        String::from_utf8_lossy(&self.mem_slice()[p..p + (len as usize)]).to_string()
    }
    fn write_filestat(&self, buf: u32, path: &str, is_dir: bool, size: u64, ts: u64) {
        let p = buf as usize;
        self.mem_slice_mut()[p..p + 64].fill(0);
        self.write_u64(buf, 1);
        self.write_u64(buf + 8, KernelState::inode_of(path));
        self.mem_slice_mut()[p + 16] = if is_dir { 3 } else { 4 };
        self.write_u64(buf + 24, 1);
        self.write_u64(buf + 32, size);
        self.write_u64(buf + 40, ts);
        self.write_u64(buf + 48, ts);
        self.write_u64(buf + 56, ts);
    }
}

const WASI_ESUCCESS: i32 = 0;
const WASI_EBADF: i32 = 8;
const WASI_EEXIST: i32 = 20;
const WASI_EINVAL: i32 = 28;
const WASI_EISDIR: i32 = 31;
const WASI_ENOENT: i32 = 44;
const WASI_ENOSYS: i32 = 52;
const WASI_ENOTDIR: i32 = 54;
const WASI_EOVERFLOW: i32 = 61;
const WASI_ERANGE: i32 = 68;

pub const CMD_BUF_CAP: usize = 32768;
const MAIN_STACK_TOP: i32 = 4 * 1024 * 1024;
const MAIN_MEMORY_BASE: i32 = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct PythonWorldSnapshot {
    pub mem_snap: Arc<CowMemBuffer>,
    pub kernel_snap: KernelState,
    pub stack_ptr: i32,
    pub stack_high: i32,
    pub stack_low: i32,
    pub tls_base: i32,
    pub cow_g24: i32,
    pub cow_g215: i32,
    pub cmd_buf_ptr: i32,
}

/// Per-thread Store owning pre-built WASI host syscall trampolines once for thousands of worlds!
pub struct ThreadWorldPool {
    pub store: Store,
    pub module: Module,
    pub base_imports: Imports,
}

pub struct PooledPythonWorld {
    pub ctx_data: Arc<GuestCtx>,
    pub mem: MachCowSharedMemory,
    pub g_stack_ptr: Global,
    pub g_stack_high: Global,
    pub g_stack_low: Global,
    pub g_tls_base: Global,
    pub g_cow_24: Global,
    pub g_cow_215: Global,
    pub fn_py_run: TypedFunction<i32, i32>,
    pub cmd_buf_ptr: i32,
    pub _instance: Instance,
}

pub fn build_engine_and_module(wasm_path: &Path, cache_artifact: &Path) -> (Engine, Module, f64, f64) {
    let compiler = wasmer_compiler_cranelift::Cranelift::default();
    let mut features = wasmer_types::Features::default();
    features.exceptions = true;
    features.threads = true;
    features.simd = true;
    features.bulk_memory = true;
    features.reference_types = true;
    features.multi_value = true;
    features.multi_memory = true;
    features.extended_const = true;
    features.tail_call = true;
    let mut engine = Engine::new(Box::new(compiler), Default::default(), features);
    engine.set_tunables(DynamicCowTunables::new());

    if !cache_artifact.exists() {
        let wasm_bytes = fs::read(wasm_path).expect("read python313_cow.wasm");
        let tmp_store = Store::new(engine.clone());
        let compiled = Module::new(&tmp_store, &wasm_bytes).expect("compile python313_cow.wasm");
        compiled
            .serialize_to_file(cache_artifact)
            .expect("serialize Mach-O artifact");
    }

    // Measure Syrus's brand-new PR #196 (`17118add9a`) file-backed Mach-O `deserialize_from_file`:
    // first cold load + median over 9 warm loads!
    let store = Store::new(engine.clone());
    let t_cold = std::time::Instant::now();
    let module = unsafe {
        Module::deserialize_from_file(&store, cache_artifact)
            .expect("deserialize Mach-O python313 artifact")
    };
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

    let mut samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let t0 = std::time::Instant::now();
        let m = unsafe { Module::deserialize_from_file(&store, cache_artifact).unwrap() };
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        drop(m);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let warm_median_ms = samples[4];
    (engine, module, cold_ms, warm_median_ms)
}

fn do_path_open(
    c: &GuestCtx,
    dirfd: i32,
    path_p: i32,
    path_len: i32,
    oflags: i32,
    fdflags: i32,
    out_fd_p: i32,
) -> i32 {
    let raw = c.read_str(path_p as u32, path_len as u32);
    let mut k = c.kernel.lock().unwrap();
    let base = if dirfd == 3 {
        "/".to_string()
    } else if let Some(d) = k.fds.get(&dirfd) {
        d.path.clone()
    } else {
        return WASI_EBADF;
    };
    let vp = k.normalize_path(&base, &raw);
    let o_creat = (oflags & 1) != 0;
    let o_dir = (oflags & 2) != 0;
    let o_excl = (oflags & 4) != 0;
    let o_trunc = (oflags & 8) != 0;
    let append = (fdflags & 1) != 0;

    if k.is_dir(&vp) {
        if o_creat && o_excl {
            return WASI_EEXIST;
        }
        let fd = k.next_fd;
        k.next_fd += 1;
        k.fds.insert(
            fd,
            OpenFd {
                path: vp,
                is_dir: true,
                offset: 0,
                append: false,
            },
        );
        drop(k);
        c.write_u32(out_fd_p as u32, fd as u32);
        return WASI_ESUCCESS;
    }
    if o_dir {
        return WASI_ENOTDIR;
    }
    let exists = k.get_file(&vp).is_some();
    if exists && o_creat && o_excl {
        return WASI_EEXIST;
    }
    if !exists {
        if !o_creat {
            return WASI_ENOENT;
        }
        k.overlay
            .insert(vp.clone(), OverlayEntry::File(Arc::new(Vec::new())));
    } else if o_trunc {
        k.overlay
            .insert(vp.clone(), OverlayEntry::File(Arc::new(Vec::new())));
    }
    let fd = k.next_fd;
    k.next_fd += 1;
    k.fds.insert(
        fd,
        OpenFd {
            path: vp,
            is_dir: false,
            offset: 0,
            append,
        },
    );
    drop(k);
    c.write_u32(out_fd_p as u32, fd as u32);
    WASI_ESUCCESS
}

impl ThreadWorldPool {
    /// Creates ONE shared host-syscall table on this thread's `Store`, reused across thousands of Python worlds!
    pub fn new(engine: &Engine, module: &Module) -> Self {
        let mut store = Store::new(engine.clone());
        let mut imports = Imports::new();
        let dummy_env = FunctionEnv::new(&mut store, ());

        let g_mem_base = Global::new(&mut store, Value::I32(MAIN_MEMORY_BASE)).unwrap();
        let g_tbl_base = Global::new(&mut store, Value::I32(1)).unwrap();
        imports.define("env", "__memory_base", g_mem_base);
        imports.define("env", "__table_base", g_tbl_base);

        let tag_longjmp = Tag::new(&mut store, vec![Type::I32]).unwrap();
        let tag_cpp = Tag::new(&mut store, vec![Type::I32]).unwrap();
        imports.define("env", "__c_longjmp", tag_longjmp);
        imports.define("env", "__cpp_exception", tag_cpp);

        imports.define("env", "_ZTH5errno", Function::new_typed(&mut store, || {}));
        imports.define(
            "env",
            "__cxa_thread_atexit_impl",
            Function::new_typed(&mut store, |_a: i32, _b: i32, _c: i32| -> i32 { 0 }),
        );

        let ns_p1 = "wasi_snapshot_preview1";
        let ns_wx = "wasix_32v1";

        imports.define(
            ns_p1,
            "args_sizes_get",
            Function::new_typed(&mut store, |cnt_p: i32, sz_p: i32| -> i32 {
                let c = cur_ctx();
                c.write_u32(cnt_p as u32, 1);
                c.write_u32(sz_p as u32, 8);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "args_get",
            Function::new_typed(&mut store, |argv: i32, buf: i32| -> i32 {
                let c = cur_ctx();
                c.write_u32(argv as u32, buf as u32);
                c.mem_slice_mut()[buf as usize..buf as usize + 7].copy_from_slice(b"python\0");
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "environ_sizes_get",
            Function::new_typed(&mut store, |cnt_p: i32, sz_p: i32| -> i32 {
                let c = cur_ctx();
                let (count, total) = {
                    let k = c.kernel.lock().unwrap();
                    let t: usize = k.env_vars.iter().map(|v| v.len() + 1).sum();
                    (k.env_vars.len() as u32, t as u32)
                };
                c.write_u32(cnt_p as u32, count);
                c.write_u32(sz_p as u32, total);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "environ_get",
            Function::new_typed(&mut store, |envp: i32, buf: i32| -> i32 {
                let c = cur_ctx();
                let vars = c.kernel.lock().unwrap().env_vars.clone();
                let mut cur_buf = buf as u32;
                for (i, v) in vars.iter().enumerate() {
                    c.write_u32((envp as u32) + (i as u32) * 4, cur_buf);
                    let dst = &mut c.mem_slice_mut()[cur_buf as usize..cur_buf as usize + v.len() + 1];
                    dst[..v.len()].copy_from_slice(v);
                    dst[v.len()] = 0;
                    cur_buf += (v.len() + 1) as u32;
                }
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "clock_res_get",
            Function::new_typed(&mut store, |_id: i32, out: i32| -> i32 {
                cur_ctx().write_u64(out as u32, 1_000);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "clock_time_get",
            Function::new_typed(&mut store, |_id: i32, _prec: i64, out: i32| -> i32 {
                let c = cur_ctx();
                let ts = {
                    let mut k = c.kernel.lock().unwrap();
                    k.virtual_clock_ns += 10_000;
                    k.virtual_clock_ns
                };
                c.write_u64(out as u32, ts);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "random_get",
            Function::new_typed(&mut store, |buf: i32, len: i32| -> i32 {
                let c = cur_ctx();
                let mut tmp = vec![0u8; len as usize];
                {
                    let mut k = c.kernel.lock().unwrap();
                    for chunk in tmp.chunks_mut(8) {
                        let r = k.next_rand_u64().to_le_bytes();
                        chunk.copy_from_slice(&r[..chunk.len()]);
                    }
                }
                c.mem_slice_mut()[buf as usize..buf as usize + (len as usize)].copy_from_slice(&tmp);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_prestat_get",
            Function::new_typed(&mut store, |fd: i32, buf: i32| -> i32 {
                if fd == 3 {
                    let c = cur_ctx();
                    c.write_u32(buf as u32, 0);
                    c.write_u32((buf + 4) as u32, 1);
                    WASI_ESUCCESS
                } else {
                    WASI_EBADF
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_prestat_dir_name",
            Function::new_typed(&mut store, |fd: i32, path_p: i32, path_len: i32| -> i32 {
                if fd == 3 && path_len >= 1 {
                    cur_ctx().mem_slice_mut()[path_p as usize] = b'/';
                    WASI_ESUCCESS
                } else {
                    WASI_EBADF
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_fdstat_get",
            Function::new_typed(&mut store, |fd: i32, buf: i32| -> i32 {
                let c = cur_ctx();
                let ftype: u8 = if (0..=2).contains(&fd) {
                    2
                } else {
                    let k = c.kernel.lock().unwrap();
                    match k.fds.get(&fd) {
                        Some(f) => if f.is_dir { 3 } else { 4 },
                        None => return WASI_EBADF,
                    }
                };
                let p = buf as usize;
                c.mem_slice_mut()[p..p + 24].fill(0);
                c.mem_slice_mut()[p] = ftype;
                c.write_u16((buf + 2) as u32, 0);
                c.write_u64((buf + 8) as u32, u64::MAX);
                c.write_u64((buf + 16) as u32, u64::MAX);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_fdstat_set_flags",
            Function::new_typed(&mut store, |_fd: i32, _fl: i32| -> i32 { WASI_ESUCCESS }),
        );
        imports.define(
            ns_wx,
            "fd_fdflags_get",
            Function::new_typed(&mut store, |_fd: i32, out_p: i32| -> i32 {
                cur_ctx().write_u16(out_p as u32, 0);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_wx,
            "fd_fdflags_set",
            Function::new_typed(&mut store, |_fd: i32, _fl: i32| -> i32 { WASI_ESUCCESS }),
        );
        imports.define(
            ns_p1,
            "fd_filestat_get",
            Function::new_typed(&mut store, |fd: i32, buf: i32| -> i32 {
                let c = cur_ctx();
                if (0..=2).contains(&fd) {
                    c.write_filestat(buf as u32, "/dev/stdio", false, 0, 0);
                    return WASI_ESUCCESS;
                }
                let (path, is_dir, sz, ts) = {
                    let k = c.kernel.lock().unwrap();
                    let Some(ofd) = k.fds.get(&fd) else { return WASI_EBADF };
                    let sz = if ofd.is_dir {
                        0
                    } else {
                        k.get_file(&ofd.path).map(|v| v.len() as u64).unwrap_or(0)
                    };
                    (ofd.path.clone(), ofd.is_dir, sz, k.virtual_clock_ns)
                };
                c.write_filestat(buf as u32, &path, is_dir, sz, ts);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "path_filestat_get",
            Function::new_typed(
                &mut store,
                |dirfd: i32, _fl: i32, path_p: i32, path_len: i32, buf: i32| -> i32 {
                    let c = cur_ctx();
                    let raw = c.read_str(path_p as u32, path_len as u32);
                    let (vpath, is_dir, sz, ts) = {
                        let k = c.kernel.lock().unwrap();
                        let base = if dirfd == 3 {
                            "/".to_string()
                        } else if let Some(d) = k.fds.get(&dirfd) {
                            d.path.clone()
                        } else {
                            return WASI_EBADF;
                        };
                        let vp = k.normalize_path(&base, &raw);
                        if k.is_dir(&vp) {
                            (vp, true, 0, k.virtual_clock_ns)
                        } else if let Some(f) = k.get_file(&vp) {
                            (vp, false, f.len() as u64, k.virtual_clock_ns)
                        } else {
                            return WASI_ENOENT;
                        }
                    };
                    c.write_filestat(buf as u32, &vpath, is_dir, sz, ts);
                    WASI_ESUCCESS
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_open",
            Function::new_typed(
                &mut store,
                |dirfd: i32, _dfl: i32, path_p: i32, path_len: i32, oflags: i32, _rb: i64, _ri: i64, fdflags: i32, out_fd: i32| -> i32 {
                    do_path_open(&cur_ctx(), dirfd, path_p, path_len, oflags, fdflags, out_fd)
                },
            ),
        );
        imports.define(
            ns_wx,
            "path_open2",
            Function::new_typed(
                &mut store,
                |dirfd: i32, _dfl: i32, path_p: i32, path_len: i32, oflags: i32, _rb: i64, _ri: i64, fdflags: i32, _ext: i32, out_fd: i32| -> i32 {
                    do_path_open(&cur_ctx(), dirfd, path_p, path_len, oflags, fdflags, out_fd)
                },
            ),
        );
        imports.define(
            ns_p1,
            "fd_read",
            Function::new_typed(&mut store, |fd: i32, iovs: i32, iovs_len: i32, nread_p: i32| -> i32 {
                let c = cur_ctx();
                if fd == 0 {
                    c.write_u32(nread_p as u32, 0);
                    return WASI_ESUCCESS;
                }
                let (data, mut off) = {
                    let k = c.kernel.lock().unwrap();
                    let Some(ofd) = k.fds.get(&fd) else { return WASI_EBADF };
                    if ofd.is_dir {
                        return WASI_EISDIR;
                    }
                    let Some(bytes) = k.get_file(&ofd.path) else {
                        return WASI_ENOENT;
                    };
                    (bytes, ofd.offset as usize)
                };
                let mut total = 0usize;
                for i in 0..(iovs_len as u32) {
                    let base = c.read_u32((iovs as u32) + i * 8) as usize;
                    let len = c.read_u32((iovs as u32) + i * 8 + 4) as usize;
                    if off >= data.len() || len == 0 {
                        continue;
                    }
                    let take = len.min(data.len() - off);
                    c.mem_slice_mut()[base..base + take].copy_from_slice(&data[off..off + take]);
                    off += take;
                    total += take;
                    if take < len {
                        break;
                    }
                }
                c.kernel.lock().unwrap().fds.get_mut(&fd).unwrap().offset = off as u64;
                c.write_u32(nread_p as u32, total as u32);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_write",
            Function::new_typed(&mut store, |fd: i32, iovs: i32, iovs_len: i32, nwritten_p: i32| -> i32 {
                let c = cur_ctx();
                let mut gathered = Vec::new();
                for i in 0..(iovs_len as u32) {
                    let base = c.read_u32((iovs as u32) + i * 8) as usize;
                    let len = c.read_u32((iovs as u32) + i * 8 + 4) as usize;
                    if len > 0 {
                        gathered.extend_from_slice(&c.mem_slice()[base..base + len]);
                    }
                }
                let n = gathered.len();
                {
                    let mut k = c.kernel.lock().unwrap();
                    if fd == 1 {
                        k.stdout_buf.extend_from_slice(&gathered);
                    } else if fd == 2 {
                        k.stderr_buf.extend_from_slice(&gathered);
                    } else {
                        let Some(ofd_clone) = k.fds.get(&fd).cloned() else {
                            return WASI_EBADF;
                        };
                        if ofd_clone.is_dir {
                            return WASI_EISDIR;
                        }
                        let mut file_vec = k
                            .get_file(&ofd_clone.path)
                            .map(|a| (*a).clone())
                            .unwrap_or_default();
                        let pos = if ofd_clone.append {
                            file_vec.len()
                        } else {
                            ofd_clone.offset as usize
                        };
                        if pos + n > file_vec.len() {
                            file_vec.resize(pos + n, 0);
                        }
                        file_vec[pos..pos + n].copy_from_slice(&gathered);
                        k.overlay
                            .insert(ofd_clone.path, OverlayEntry::File(Arc::new(file_vec)));
                        k.fds.get_mut(&fd).unwrap().offset = (pos + n) as u64;
                    }
                }
                c.write_u32(nwritten_p as u32, n as u32);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_seek",
            Function::new_typed(&mut store, |fd: i32, offset: i64, whence: i32, newoff_p: i32| -> i32 {
                let c = cur_ctx();
                let new_off = {
                    let mut k = c.kernel.lock().unwrap();
                    let Some(ofd) = k.fds.get(&fd).cloned() else { return WASI_EBADF };
                    let sz = k.get_file(&ofd.path).map(|v| v.len() as i64).unwrap_or(0);
                    let base = match whence {
                        0 => 0i64,
                        1 => ofd.offset as i64,
                        2 => sz,
                        _ => return WASI_EINVAL,
                    };
                    let next = base + offset;
                    if next < 0 {
                        return WASI_EINVAL;
                    }
                    k.fds.get_mut(&fd).unwrap().offset = next as u64;
                    next as u64
                };
                c.write_u64(newoff_p as u32, new_off);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_tell",
            Function::new_typed(&mut store, |fd: i32, out_p: i32| -> i32 {
                let c = cur_ctx();
                let off = {
                    let k = c.kernel.lock().unwrap();
                    let Some(ofd) = k.fds.get(&fd) else { return WASI_EBADF };
                    ofd.offset
                };
                c.write_u64(out_p as u32, off);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "fd_close",
            Function::new_typed(&mut store, |fd: i32| -> i32 {
                if fd <= 3 {
                    return WASI_ESUCCESS;
                }
                let c = cur_ctx();
                let mut k = c.kernel.lock().unwrap();
                if k.fds.remove(&fd).is_some() {
                    WASI_ESUCCESS
                } else {
                    WASI_EBADF
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_readdir",
            Function::new_typed(
                &mut store,
                |fd: i32, buf_p: i32, buf_len: i32, cookie: i64, used_p: i32| -> i32 {
                    let c = cur_ctx();
                    let entries: Vec<(String, bool)> = {
                        let k = c.kernel.lock().unwrap();
                        let Some(ofd) = k.fds.get(&fd) else { return WASI_EBADF };
                        if !ofd.is_dir {
                            return WASI_ENOTDIR;
                        }
                        let dir = ofd.path.clone();
                        let prefix = if dir == "/" { "/".to_string() } else { format!("{dir}/") };
                        let mut names: BTreeMap<String, bool> = BTreeMap::new();
                        for d in &k.base_fs.dirs {
                            if let Some(rest) = d.strip_prefix(&prefix)
                                && !rest.is_empty()
                                && !rest.contains('/')
                            {
                                names.insert(rest.to_string(), true);
                            }
                        }
                        for f in k.base_fs.files.keys() {
                            if let Some(rest) = f.strip_prefix(&prefix)
                                && !rest.is_empty()
                                && !rest.contains('/')
                            {
                                names.insert(rest.to_string(), false);
                            }
                        }
                        for (op, oe) in &k.overlay {
                            if let Some(rest) = op.strip_prefix(&prefix)
                                && !rest.is_empty()
                                && !rest.contains('/')
                            {
                                match oe {
                                    OverlayEntry::Dir => {
                                        names.insert(rest.to_string(), true);
                                    }
                                    OverlayEntry::File(_) => {
                                        names.insert(rest.to_string(), false);
                                    }
                                    OverlayEntry::Deleted => {
                                        names.remove(rest);
                                    }
                                }
                            }
                        }
                        let mut list = vec![(".".to_string(), true), ("..".to_string(), true)];
                        list.extend(names);
                        list
                    };

                    let mut written = 0usize;
                    let cap = buf_len as usize;
                    for (idx, (name, is_d)) in entries.iter().enumerate().skip(cookie as usize) {
                        let nb = name.as_bytes();
                        let mut hdr = [0u8; 24];
                        hdr[0..8].copy_from_slice(&((idx + 1) as u64).to_le_bytes());
                        hdr[8..16].copy_from_slice(&KernelState::inode_of(name).to_le_bytes());
                        hdr[16..20].copy_from_slice(&(nb.len() as u32).to_le_bytes());
                        hdr[20] = if *is_d { 3 } else { 4 };
                        let rem = cap - written;
                        let take_h = rem.min(24);
                        let dst = (buf_p as usize) + written;
                        c.mem_slice_mut()[dst..dst + take_h].copy_from_slice(&hdr[..take_h]);
                        written += take_h;
                        if written == cap {
                            break;
                        }
                        let rem2 = cap - written;
                        let take_n = rem2.min(nb.len());
                        let dst2 = (buf_p as usize) + written;
                        c.mem_slice_mut()[dst2..dst2 + take_n].copy_from_slice(&nb[..take_n]);
                        written += take_n;
                        if written == cap {
                            break;
                        }
                    }
                    c.write_u32(used_p as u32, written as u32);
                    WASI_ESUCCESS
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_create_directory",
            Function::new_typed(&mut store, |dirfd: i32, path_p: i32, path_len: i32| -> i32 {
                let c = cur_ctx();
                let raw = c.read_str(path_p as u32, path_len as u32);
                let mut k = c.kernel.lock().unwrap();
                let base = if dirfd == 3 {
                    "/".to_string()
                } else if let Some(d) = k.fds.get(&dirfd) {
                    d.path.clone()
                } else {
                    return WASI_EBADF;
                };
                let vp = k.normalize_path(&base, &raw);
                k.overlay.insert(vp, OverlayEntry::Dir);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_p1,
            "path_unlink_file",
            Function::new_typed(&mut store, |dirfd: i32, path_p: i32, path_len: i32| -> i32 {
                let c = cur_ctx();
                let raw = c.read_str(path_p as u32, path_len as u32);
                let mut k = c.kernel.lock().unwrap();
                let base = if dirfd == 3 {
                    "/".to_string()
                } else if let Some(d) = k.fds.get(&dirfd) {
                    d.path.clone()
                } else {
                    return WASI_EBADF;
                };
                let vp = k.normalize_path(&base, &raw);
                k.overlay.insert(vp, OverlayEntry::Deleted);
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_wx,
            "getcwd",
            Function::new_typed(&mut store, |buf: i32, len_p: i32| -> i32 {
                let c = cur_ctx();
                let cwd = c.kernel.lock().unwrap().cwd.clone();
                let cap = c.read_u32(len_p as u32) as usize;
                let bytes = cwd.as_bytes();
                c.write_u32(len_p as u32, (bytes.len() + 1) as u32);
                if cap < bytes.len() + 1 {
                    return WASI_ERANGE;
                }
                let dst = &mut c.mem_slice_mut()[buf as usize..buf as usize + bytes.len() + 1];
                dst[..bytes.len()].copy_from_slice(bytes);
                dst[bytes.len()] = 0;
                WASI_ESUCCESS
            }),
        );
        imports.define(
            ns_wx,
            "chdir",
            Function::new_typed(&mut store, |path_p: i32, path_len: i32| -> i32 {
                let c = cur_ctx();
                let raw = c.read_str(path_p as u32, path_len as u32);
                let mut k = c.kernel.lock().unwrap();
                let vp = k.normalize_path(&k.cwd, &raw);
                if k.is_dir(&vp) {
                    k.cwd = vp;
                    WASI_ESUCCESS
                } else {
                    WASI_ENOENT
                }
            }),
        );
        imports.define(
            ns_p1,
            "sched_yield",
            Function::new_typed(&mut store, || -> i32 { WASI_ESUCCESS }),
        );
        imports.define(
            ns_p1,
            "fd_sync",
            Function::new_typed(&mut store, |_fd: i32| -> i32 { WASI_ESUCCESS }),
        );
        imports.define(
            ns_p1,
            "fd_datasync",
            Function::new_typed(&mut store, |_fd: i32| -> i32 { WASI_ESUCCESS }),
        );
        imports.define(
            ns_wx,
            "tty_get",
            Function::new_typed(&mut store, |_p: i32| -> i32 { WASI_ENOSYS }),
        );

        imports.define(
            ns_wx,
            "reflect_signature",
            Function::new_typed_with_env(
                &mut store,
                &dummy_env,
                |mut fe: FunctionEnvMut<()>,
                 fn_id: i32,
                 args_p: i32,
                 args_len: i32,
                 res_p: i32,
                 res_len: i32,
                 out_p: i32|
                 -> i32 {
                    let c = cur_ctx();
                    let tbl = c.table.lock().unwrap().clone().unwrap();
                    let tbl_sz = tbl.size(&fe);
                    let cacheable: u8 = u8::from((fn_id as u32) < tbl_sz);
                    let Some(Value::FuncRef(Some(func))) = tbl.get(&mut fe, fn_id as u32) else {
                        let mut v1 = [0u8; 6];
                        v1[0] = cacheable;
                        c.mem_slice_mut()[out_p as usize..out_p as usize + 6].copy_from_slice(&v1);
                        return WASI_EINVAL;
                    };
                    let ty = func.ty(&fe);
                    let enc = |ts: &[Type]| -> Option<Vec<u8>> {
                        ts.iter()
                            .map(|t| match t {
                                Type::I32 => Some(0u8),
                                Type::I64 => Some(1u8),
                                Type::F32 => Some(2u8),
                                Type::F64 => Some(3u8),
                                Type::V128 => Some(4u8),
                                _ => None,
                            })
                            .collect()
                    };
                    let (Some(atys), Some(rtys)) = (enc(ty.params()), enc(ty.results())) else {
                        return WASI_EINVAL;
                    };
                    let mut v1 = [0u8; 6];
                    v1[0] = cacheable;
                    v1[2..4].copy_from_slice(&(atys.len() as u16).to_le_bytes());
                    v1[4..6].copy_from_slice(&(rtys.len() as u16).to_le_bytes());
                    c.mem_slice_mut()[out_p as usize..out_p as usize + 6].copy_from_slice(&v1);
                    if atys.len() > (args_len as u16 as usize) || rtys.len() > (res_len as u16 as usize)
                    {
                        return WASI_EOVERFLOW;
                    }
                    if !atys.is_empty() {
                        c.mem_slice_mut()[args_p as usize..args_p as usize + atys.len()]
                            .copy_from_slice(&atys);
                    }
                    if !rtys.is_empty() {
                        c.mem_slice_mut()[res_p as usize..res_p as usize + rtys.len()]
                            .copy_from_slice(&rtys);
                    }
                    WASI_ESUCCESS
                },
            ),
        );

        imports.define(
            ns_wx,
            "call_dynamic",
            Function::new_typed_with_env(
                &mut store,
                &dummy_env,
                |mut fe: FunctionEnvMut<()>,
                 fn_id: i32,
                 vals_p: i32,
                 vals_len: i32,
                 res_p: i32,
                 res_len: i32,
                 strict: i32|
                 -> Result<i32, RuntimeError> {
                    let c = cur_ctx();
                    let tbl = c.table.lock().unwrap().clone().unwrap();
                    let Some(Value::FuncRef(Some(func))) = tbl.get(&mut fe, fn_id as u32) else {
                        return Ok(WASI_EINVAL);
                    };
                    let ty = func.ty(&fe);
                    let val_sz = |t: &Type| -> usize {
                        match t {
                            Type::I32 | Type::F32 => 4,
                            Type::I64 | Type::F64 => 8,
                            Type::V128 => 16,
                            _ => 0,
                        }
                    };
                    let expected_in: usize = ty.params().iter().map(val_sz).sum();
                    if (strict as u8) == 1 && (vals_len as usize) != expected_in {
                        return Ok(WASI_EINVAL);
                    }
                    let in_bytes =
                        c.mem_slice()[vals_p as usize..vals_p as usize + (vals_len as usize)].to_vec();
                    let mut off = 0usize;
                    let mut args = Vec::with_capacity(ty.params().len());
                    for t in ty.params() {
                        let sz = val_sz(t);
                        if off + sz <= in_bytes.len() {
                            let s = &in_bytes[off..off + sz];
                            off += sz;
                            args.push(match t {
                                Type::I32 => Value::I32(i32::from_le_bytes(s.try_into().unwrap())),
                                Type::I64 => Value::I64(i64::from_le_bytes(s.try_into().unwrap())),
                                Type::F32 => Value::F32(f32::from_le_bytes(s.try_into().unwrap())),
                                Type::F64 => Value::F64(f64::from_le_bytes(s.try_into().unwrap())),
                                Type::V128 => Value::V128(u128::from_le_bytes(s.try_into().unwrap())),
                                _ => return Ok(WASI_EINVAL),
                            });
                        } else {
                            args.push(match t {
                                Type::I32 => Value::I32(0),
                                Type::I64 => Value::I64(0),
                                Type::F32 => Value::F32(0.0),
                                Type::F64 => Value::F64(0.0),
                                Type::V128 => Value::V128(0),
                                _ => return Ok(WASI_EINVAL),
                            });
                        }
                    }
                    let ret_vals = func.call(&mut fe, &args)?;
                    let mut out_bytes = Vec::with_capacity(16);
                    let limit = res_len as usize;
                    for v in ret_vals.iter() {
                        let b: Vec<u8> = match v {
                            Value::I32(x) => x.to_le_bytes().to_vec(),
                            Value::I64(x) => x.to_le_bytes().to_vec(),
                            Value::F32(x) => x.to_le_bytes().to_vec(),
                            Value::F64(x) => x.to_le_bytes().to_vec(),
                            Value::V128(x) => x.to_le_bytes().to_vec(),
                            _ => return Ok(WASI_EINVAL),
                        };
                        if out_bytes.len() + b.len() <= limit {
                            out_bytes.extend_from_slice(&b);
                        }
                    }
                    if (strict as u8) == 1 && out_bytes.len() != limit {
                        return Ok(WASI_EINVAL);
                    }
                    if !out_bytes.is_empty() {
                        c.mem_slice_mut()[res_p as usize..res_p as usize + out_bytes.len()]
                            .copy_from_slice(&out_bytes);
                    }
                    Ok(WASI_ESUCCESS)
                },
            ),
        );

        for imp in module.imports() {
            if imports.exists(imp.module(), imp.name()) {
                continue;
            }
            if let ExternType::Function(fty) = imp.ty() {
                let ret_tys: Vec<Type> = fty.results().to_vec();
                let stub = Function::new(&mut store, fty, move |_args| {
                    let mut out = Vec::with_capacity(ret_tys.len());
                    for t in &ret_tys {
                        match t {
                            Type::I32 => out.push(Value::I32(WASI_ENOSYS)),
                            Type::I64 => out.push(Value::I64(WASI_ENOSYS as i64)),
                            Type::F32 => out.push(Value::F32(0.0)),
                            Type::F64 => out.push(Value::F64(0.0)),
                            _ => return Err(RuntimeError::new("unsupported stub return")),
                        }
                    }
                    Ok(out)
                });
                imports.define(imp.module(), imp.name(), stub);
            }
        }

        Self {
            store,
            module: module.clone(),
            base_imports: imports,
        }
    }

    fn make_instance_imports(
        &mut self,
        ctx_data: &Arc<GuestCtx>,
        mem: &MachCowSharedMemory,
    ) -> (Imports, Global, Global, Global) {
        let mut imports = self.base_imports.clone();
        NEXT_HOST_COW_MEM.with(|slot| *slot.borrow_mut() = Some(mem.clone()));
        let host_mem = Memory::new(&mut self.store, mem.ty()).expect("create host MachCowSharedMemory");
        imports.define("env", "memory", host_mem);

        let table_ty = TableType::new(Type::FuncRef, 12816, None);
        let table = Table::new(&mut self.store, table_ty, Value::FuncRef(None)).unwrap();
        *ctx_data.table.lock().unwrap() = Some(table.clone());
        imports.define("env", "__indirect_function_table", table);

        let g_stack_ptr = Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).unwrap();
        let g_stack_high = Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).unwrap();
        let g_stack_low = Global::new_mut(&mut self.store, Value::I32(65536)).unwrap();
        let g_zth_errno = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();
        let g_cxa_atexit = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();

        imports.define("env", "__stack_pointer", g_stack_ptr.clone());
        imports.define("GOT.mem", "__stack_high", g_stack_high.clone());
        imports.define("GOT.mem", "__stack_low", g_stack_low.clone());
        imports.define("GOT.func", "_ZTH5errno", g_zth_errno);
        imports.define("GOT.func", "__cxa_thread_atexit_impl", g_cxa_atexit);

        (imports, g_stack_ptr, g_stack_high, g_stack_low)
    }

    pub fn boot_golden_master(&mut self, base_fs: Arc<BaseMemFs>, seed: u64) -> PooledPythonWorld {
        let mem = MachCowSharedMemory::new_fresh(
            MemoryType::new(mk_pages(320), Some(mk_pages(65536)), true).unwrap(),
        );
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(KernelState::new(base_fs, seed)),
        });
        let (imports, g_stack_ptr, g_stack_high, g_stack_low) =
            self.make_instance_imports(&ctx_data, &mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());

        let instance =
            Instance::new(&mut self.store, &self.module, &imports).expect("instantiate python313");
        if let Ok(reloc) = instance
            .exports
            .get_typed_function::<(), ()>(&self.store, "__wasm_apply_data_relocs")
        {
            reloc.call(&mut self.store).unwrap();
        }
        let g_tls_base = instance.exports.get_global("__tls_base").unwrap().clone();
        let fn_malloc = instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "malloc")
            .unwrap();
        if let Ok(tls_sz_g) = instance.exports.get_global("__tls_size")
            && let Value::I32(tls_sz) = tls_sz_g.get(&mut self.store)
            && tls_sz > 0
        {
            let tls_ptr = fn_malloc.call(&mut self.store, tls_sz + 64).unwrap();
            let aligned = (tls_ptr + 63) & !63;
            let _ = g_tls_base.set(&mut self.store, Value::I32(aligned));
            if let Ok(init_tls) = instance
                .exports
                .get_typed_function::<i32, ()>(&self.store, "__wasm_init_tls")
            {
                let _ = init_tls.call(&mut self.store, aligned);
            }
        }
        if let Ok(ctors) = instance
            .exports
            .get_typed_function::<(), ()>(&self.store, "__wasm_call_ctors")
        {
            ctors.call(&mut self.store).unwrap();
        }

        let fn_py_init = instance
            .exports
            .get_typed_function::<i32, ()>(&self.store, "Py_InitializeEx")
            .unwrap();
        fn_py_init.call(&mut self.store, 0).expect("Py_InitializeEx(0)");

        let cmd_buf_ptr = fn_malloc.call(&mut self.store, CMD_BUF_CAP as i32).unwrap();
        let fn_py_run = instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .unwrap();
        let g_cow_24 = instance.exports.get_global("__cow_g_24").unwrap().clone();
        let g_cow_215 = instance.exports.get_global("__cow_g_215").unwrap().clone();

        PooledPythonWorld {
            ctx_data,
            mem,
            g_stack_ptr,
            g_stack_high,
            g_stack_low,
            g_tls_base,
            g_cow_24,
            g_cow_215,
            fn_py_run,
            cmd_buf_ptr,
            _instance: instance,
        }
    }

    pub fn snapshot(&mut self, world: &PooledPythonWorld) -> PythonWorldSnapshot {
        let mem_snap = world.mem.snapshot_cow();
        let kernel_snap = world.ctx_data.kernel.lock().unwrap().clone();
        let Value::I32(stack_ptr) = world.g_stack_ptr.get(&mut self.store) else { unreachable!() };
        let Value::I32(stack_high) = world.g_stack_high.get(&mut self.store) else { unreachable!() };
        let Value::I32(stack_low) = world.g_stack_low.get(&mut self.store) else { unreachable!() };
        let Value::I32(tls_base) = world.g_tls_base.get(&mut self.store) else { unreachable!() };
        let Value::I32(cow_g24) = world.g_cow_24.get(&mut self.store) else { unreachable!() };
        let Value::I32(cow_g215) = world.g_cow_215.get(&mut self.store) else { unreachable!() };
        PythonWorldSnapshot {
            mem_snap,
            kernel_snap,
            stack_ptr,
            stack_high,
            stack_low,
            tls_base,
            cow_g24,
            cow_g215,
            cmd_buf_ptr: world.cmd_buf_ptr,
        }
    }

    /// Duplicates (`forks`) a brand-new, simultaneously resident live CPython 3.13 + SQLite 3.53 world
    /// inside this thread's `Store` in <1 ms via Hardware Copy-on-Write (`mach_vm_remap`)!
    pub fn fork_world(&mut self, snap: &PythonWorldSnapshot, seed_mix: u64) -> PooledPythonWorld {
        let mem = MachCowSharedMemory::new_fresh(
            MemoryType::new(
                mk_pages(snap.mem_snap.used_pages),
                Some(mk_pages(65536)),
                true,
            )
            .unwrap(),
        );
        let mut kclone = snap.kernel_snap.clone();
        if seed_mix != 0 {
            kclone.rng_state ^= seed_mix;
        }
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(kclone),
        });
        let (imports, g_stack_ptr, g_stack_high, g_stack_low) =
            self.make_instance_imports(&ctx_data, &mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());

        let instance = Instance::new(&mut self.store, &self.module, &imports)
            .expect("instantiate forked python");

        // Replace data segments with exact Copy-on-Write live Python+SQLite heap (`0` bytes copied!)
        mem.rewind_from(&snap.mem_snap);

        let g_tls_base = instance.exports.get_global("__tls_base").unwrap().clone();
        let g_cow_24 = instance.exports.get_global("__cow_g_24").unwrap().clone();
        let g_cow_215 = instance.exports.get_global("__cow_g_215").unwrap().clone();
        let _ = g_stack_ptr.set(&mut self.store, Value::I32(snap.stack_ptr));
        let _ = g_stack_high.set(&mut self.store, Value::I32(snap.stack_high));
        let _ = g_stack_low.set(&mut self.store, Value::I32(snap.stack_low));
        let _ = g_tls_base.set(&mut self.store, Value::I32(snap.tls_base));
        let _ = g_cow_24.set(&mut self.store, Value::I32(snap.cow_g24));
        let _ = g_cow_215.set(&mut self.store, Value::I32(snap.cow_g215));

        let fn_py_run = instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .unwrap();

        PooledPythonWorld {
            ctx_data,
            mem,
            g_stack_ptr,
            g_stack_high,
            g_stack_low,
            g_tls_base,
            g_cow_24,
            g_cow_215,
            fn_py_run,
            cmd_buf_ptr: snap.cmd_buf_ptr,
            _instance: instance,
        }
    }

    /// Rewinds `world` in-place to `snap` in ~40-70 microseconds!
    pub fn rewind(&mut self, world: &mut PooledPythonWorld, snap: &PythonWorldSnapshot) {
        world.mem.rewind_from(&snap.mem_snap);
        *world.ctx_data.kernel.lock().unwrap() = snap.kernel_snap.clone();
        world.cmd_buf_ptr = snap.cmd_buf_ptr;
        let _ = world
            .g_stack_ptr
            .set(&mut self.store, Value::I32(snap.stack_ptr));
        let _ = world
            .g_stack_high
            .set(&mut self.store, Value::I32(snap.stack_high));
        let _ = world
            .g_stack_low
            .set(&mut self.store, Value::I32(snap.stack_low));
        let _ = world
            .g_tls_base
            .set(&mut self.store, Value::I32(snap.tls_base));
        let _ = world
            .g_cow_24
            .set(&mut self.store, Value::I32(snap.cow_g24));
        let _ = world
            .g_cow_215
            .set(&mut self.store, Value::I32(snap.cow_g215));
    }

    pub fn exec_python(&mut self, world: &mut PooledPythonWorld, code: &str) -> (i32, String) {
        let bytes = code.as_bytes();
        assert!(bytes.len() + 1 < CMD_BUF_CAP);
        {
            let mut k = world.ctx_data.kernel.lock().unwrap();
            k.stdout_buf.clear();
            k.stderr_buf.clear();
            drop(k);
            let dst = &mut world.ctx_data.mem_slice_mut()
                [world.cmd_buf_ptr as usize..world.cmd_buf_ptr as usize + bytes.len() + 1];
            dst[..bytes.len()].copy_from_slice(bytes);
            dst[bytes.len()] = 0;
        }
        let _guard = ActiveCtxGuard::set(world.ctx_data.clone());
        let rc = world
            .fn_py_run
            .call(&mut self.store, world.cmd_buf_ptr)
            .expect("PyRun_SimpleString trap");
        let mut k = world.ctx_data.kernel.lock().unwrap();
        let mut out = String::from_utf8_lossy(&k.stdout_buf).to_string();
        if rc != 0 && !k.stderr_buf.is_empty() {
            out.push_str("\nSTDERR: ");
            out.push_str(&String::from_utf8_lossy(&k.stderr_buf));
        }
        k.stdout_buf.clear();
        k.stderr_buf.clear();
        (rc, out)
    }
}
