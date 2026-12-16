// Hardware Copy-on-Write (`mach_vm_remap`) Complete-Python 3.13 + SQLite 3.53 World Engine
// Powered by Wasmer 8 (`wasmer-engine` commit `17118add9a` — Syrus's Mach-O file-backed mapping patch).

mod exchange;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    ContentAddressedArtifactCache, CowLinearMemory, CowMemoryBuffer, CowOverlayVfs, Engine,
    ExternType, Function, FunctionEnv, FunctionEnvMut, Global, Imports, Instance, Memory, Module,
    RuntimeError, Store, Table, Tag, TypedFunction, Value, VfsBaseLayer, VfsResourceQuota, VfsStat,
    WASI_EBADF, WASI_EINVAL, WASI_ENOENT, WASI_ENOEXEC, WASI_ENOSYS, WASI_EOVERFLOW, WASI_ERANGE,
    WASI_ESUCCESS, WorldExecutor, WorldSlot,
};
use wasmer_types::{
    MemoryStyle, MemoryType, Pages, TableType, Type, WASM_PAGE_SIZE,
};
use wasmer_vm::{LinearMemory, VMMemoryDefinition};

pub type CowMemBuffer = CowMemoryBuffer;
pub type MachCowSharedMemory = CowLinearMemory;

thread_local! {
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

/// Virtual reservation per CPython 3.13 + SQLite 3.53 world: 128 MiB (2,048 Wasm pages).
/// Physical RAM committed at fork time via `wasmer_engine::CowMemoryBuffer` (`mach_vm_remap`) = 0 bytes!
pub const PY_MAX_RESERVATION_BYTES: usize = 128 * 1024 * 1024;
pub const PY_MAX_PAGES: u32 = (PY_MAX_RESERVATION_BYTES / WASM_PAGE_SIZE) as u32;

// ============================================================================
// Shared In-Memory Base Filesystem + Engine-Native Per-World CoW Overlay VFS
// ============================================================================

pub type BaseMemFs = VfsBaseLayer;

#[derive(Clone, Debug)]
pub struct DylinkMeta {
    pub mem_size: u32,
    pub mem_align_p2: u32,
    pub table_size: u32,
    pub table_align_p2: u32,
    pub tls_exports: BTreeSet<String>,
}

pub fn parse_dylink0(wasm: &[u8]) -> DylinkMeta {
    fn read_leb_u32(b: &[u8], mut p: usize) -> Option<(u32, usize)> {
        let mut res: u32 = 0;
        let mut shift: u32 = 0;
        loop {
            let byte = *b.get(p)?;
            p += 1;
            res |= ((byte & 0x7f) as u32) << shift;
            if (byte & 0x80) == 0 {
                return Some((res, p));
            }
            shift += 7;
            if shift >= 35 {
                return None;
            }
        }
    }

    let mut meta = DylinkMeta {
        mem_size: 0,
        mem_align_p2: 4,
        table_size: 0,
        table_align_p2: 0,
        tls_exports: BTreeSet::new(),
    };
    if wasm.len() < 8 || &wasm[0..8] != b"\0asm\x01\0\0\0" {
        return meta;
    }
    let mut p = 8usize;
    while p < wasm.len() {
        let sid = wasm[p];
        p += 1;
        let Some((slen, next_p)) = read_leb_u32(wasm, p) else {
            break;
        };
        p = next_p;
        let end_sec = p.saturating_add(slen as usize);
        if end_sec > wasm.len() {
            break;
        }
        let sec = &wasm[p..end_sec];
        p = end_sec;
        if sid == 0
            && let Some((nlen, q0)) = read_leb_u32(sec, 0)
            && q0 + (nlen as usize) <= sec.len()
        {
            let cname = &sec[q0..q0 + (nlen as usize)];
            let mut q = q0 + (nlen as usize);
            if cname == b"dylink.0" {
                while q < sec.len() {
                    let sub_id = sec[q];
                    q += 1;
                    let Some((sub_len, q_sub)) = read_leb_u32(sec, q) else {
                        break;
                    };
                    q = q_sub;
                    let sub_end = q.saturating_add(sub_len as usize);
                    if sub_end > sec.len() {
                        break;
                    }
                    let sub = &sec[q..sub_end];
                    q = sub_end;
                    if sub_id == 1 {
                        if let Some((ms, r1)) = read_leb_u32(sub, 0)
                            && let Some((ma, r2)) = read_leb_u32(sub, r1)
                            && let Some((ts, r3)) = read_leb_u32(sub, r2)
                            && let Some((ta, _)) = read_leb_u32(sub, r3)
                        {
                            meta.mem_size = ms;
                            meta.mem_align_p2 = ma;
                            meta.table_size = ts;
                            meta.table_align_p2 = ta;
                        }
                    } else if sub_id == 3
                        && let Some((cnt, mut r)) = read_leb_u32(sub, 0)
                    {
                        for _ in 0..cnt {
                            let Some((sl, r1)) = read_leb_u32(sub, r) else {
                                break;
                            };
                            if r1 + (sl as usize) > sub.len() {
                                break;
                            }
                            let sname =
                                String::from_utf8_lossy(&sub[r1..r1 + (sl as usize)]).to_string();
                            let Some((flags, r2)) = read_leb_u32(sub, r1 + (sl as usize)) else {
                                break;
                            };
                            r = r2;
                            if (flags & 0x04) != 0 {
                                meta.tls_exports.insert(sname);
                            }
                        }
                    }
                }
            }
        }
    }
    meta
}

#[derive(Clone)]
pub struct SharedDylinkCache {
    pub engine: Engine,
    pub main_tls_exports: Arc<BTreeSet<String>>,
    pub cache_dir: Option<PathBuf>,
    pub artifact_cache: Option<ContentAddressedArtifactCache>,
    pub modules: Arc<Mutex<BTreeMap<String, (DylinkMeta, Module)>>>,
}

impl SharedDylinkCache {
    pub fn new(engine: &Engine) -> Self {
        Self::with_cache_dir(engine, None)
    }

    pub fn with_artifact_cache(engine: &Engine, artifact_cache: ContentAddressedArtifactCache) -> Self {
        let mut s = Self::with_cache_dir(engine, None);
        s.artifact_cache = Some(artifact_cache);
        s
    }

    pub fn with_cache_dir(engine: &Engine, cache_dir: Option<PathBuf>) -> Self {
        if let Some(ref d) = cache_dir {
            let _ = fs::create_dir_all(d);
        }
        let mut tls = BTreeSet::new();
        for s in [
            "errno",
            "__wasilibc_pthread_self",
            "__vfork_jump_free_index",
            "__vfork_jump",
            "__wasm_lpad_context",
            "_Py_tss_tstate",
            "_mi_heap_default",
            "pkgcontext",
        ] {
            tls.insert(s.to_string());
        }
        Self {
            engine: engine.clone(),
            main_tls_exports: Arc::new(tls),
            cache_dir,
            artifact_cache: None,
            modules: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn try_load_cached_module(&self, vfs_path: &str) -> Option<Module> {
        if let Some(hit) = self.modules.lock().unwrap().get(vfs_path).cloned() {
            return Some(hit.1);
        }
        let cdir = self.cache_dir.as_ref()?;
        let safe_name = vfs_path
            .trim_start_matches('/')
            .replace(['/', '\\', ':'], "__")
            + ".wasmu";
        let art_path = cdir.join(safe_name);
        if !art_path.is_file() {
            return None;
        }
        let tmp_store = Store::new(self.engine.clone());
        let compiled = unsafe { Module::deserialize_from_file(&tmp_store, &art_path).ok()? };
        let dummy_meta = DylinkMeta {
            mem_size: 0,
            mem_align_p2: 4,
            table_size: 0,
            table_align_p2: 0,
            tls_exports: BTreeSet::new(),
        };
        let mut guard = self.modules.lock().unwrap();
        let entry = guard
            .entry(vfs_path.to_string())
            .or_insert_with(|| (dummy_meta, compiled));
        Some(entry.1.clone())
    }

    pub fn get_or_compile(
        &self,
        vfs_path: &str,
        wasm_bytes: &[u8],
    ) -> Result<(DylinkMeta, Module), String> {
        if let Some(hit) = self.modules.lock().unwrap().get(vfs_path).cloned() {
            return Ok(hit);
        }
        let meta = parse_dylink0(wasm_bytes);
        let tmp_store = Store::new(self.engine.clone());
        let compiled = if let Some(ref ac) = self.artifact_cache {
            ac.get_or_compile(&tmp_store, wasm_bytes)
                .map_err(|e| format!("artifact cache get_or_compile `{vfs_path}`: {e}"))?
                .0
        } else if let Some(ref cdir) = self.cache_dir {
            let safe_name = vfs_path
                .trim_start_matches('/')
                .replace(['/', '\\', ':'], "__")
                + ".wasmu";
            let art_path = cdir.join(safe_name);
            if art_path.is_file() {
                unsafe {
                    Module::deserialize_from_file(&tmp_store, &art_path).map_err(|e| {
                        format!("deserialize cached side module `{}`: {e}", art_path.display())
                    })?
                }
            } else {
                let m = Module::new(&tmp_store, wasm_bytes)
                    .map_err(|e| format!("failed to compile WASIX side module `{vfs_path}`: {e}"))?;
                let _ = m.serialize_to_file(&art_path);
                m
            }
        } else {
            Module::new(&tmp_store, wasm_bytes)
                .map_err(|e| format!("failed to compile WASIX side module `{vfs_path}`: {e}"))?
        };
        let mut guard = self.modules.lock().unwrap();
        let entry = guard
            .entry(vfs_path.to_string())
            .or_insert_with(|| (meta, compiled));
        Ok(entry.clone())
    }
}

#[derive(Clone, Debug)]
pub struct DylinkModRecord {
    pub handle_id: u32,
    pub vfs_path: String,
    pub mem_base: i32,
    pub table_base: u32,
    #[allow(dead_code)]
    pub table_size: u32,
    pub sym_slots: BTreeMap<String, u32>,
}

#[derive(Clone)]
pub struct KernelState {
    #[allow(dead_code)]
    pub base_fs: Arc<BaseMemFs>,
    pub vfs: CowOverlayVfs,
    pub cwd: String,
    pub virtual_clock_ns: u64,
    pub rng_state: u64,
    pub env_vars: Vec<Vec<u8>>,
    pub dl_handles: Vec<DylinkModRecord>,
}

impl KernelState {
    pub fn new(base_fs: Arc<BaseMemFs>, seed: u64) -> Self {
        Self::new_with_quota(base_fs, seed, VfsResourceQuota::default())
    }

    pub fn new_with_quota(
        base_fs: Arc<BaseMemFs>,
        seed: u64,
        quota: VfsResourceQuota,
    ) -> Self {
        let vfs = CowOverlayVfs::with_quota(Arc::clone(&base_fs), quota);
        let prefix =
            "/nix/store/wf0002v5izqcb7kg59n8cilx58lcp373-python3-static-wasm32-unknown-wasi-3.13.15";
        let env_vars = vec![
            format!("PYTHONHOME={prefix}").into_bytes(),
            format!("PYTHONPATH=/world:/wheels:{prefix}/lib/python3.13").into_bytes(),
            b"PYTHONDONTWRITEBYTECODE=1".to_vec(),
            b"PYTHONHASHSEED=0".to_vec(),
            b"PYTHONIOENCODING=utf-8".to_vec(),
            b"HOME=/world".to_vec(),
            b"TMPDIR=/tmp".to_vec(),
        ];
        Self {
            base_fs,
            vfs,
            cwd: "/world".to_string(),
            virtual_clock_ns: 1_765_800_000_000_000_000,
            rng_state: seed ^ 0x9E37_79B9_7F4A_7C15,
            env_vars,
            dl_handles: Vec::new(),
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
        CowOverlayVfs::normalize_path(base_dir, raw)
    }

    pub fn is_dir(&self, path: &str) -> bool {
        self.vfs.is_dir(path)
    }

    pub fn get_file(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        self.vfs.get_file(path)
    }
}

pub struct DylinkWorldHandles {
    pub wasm_mem: Memory,
    pub stack_pointer: Global,
    pub main_instance: Instance,
    pub side_instances: Vec<Instance>,
    pub side_weak_cells: Vec<Vec<Arc<Mutex<Option<Function>>>>>,
}

pub struct GuestCtx {
    pub mem: MachCowSharedMemory,
    pub table: Mutex<Option<Table>>,
    pub kernel: Mutex<KernelState>,
    pub dylink_handles: Mutex<Option<DylinkWorldHandles>>,
}

impl GuestCtx {
    #[inline]
    pub fn mem_slice_mut(&self) -> &mut [u8] {
        unsafe {
            let def = VMMemoryDefinition::load(self.mem.vmmemory());
            std::slice::from_raw_parts_mut(def.base, def.current_length)
        }
    }
    #[inline]
    pub fn mem_slice(&self) -> &[u8] {
        unsafe {
            let def = VMMemoryDefinition::load(self.mem.vmmemory());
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
    fn write_filestat(&self, buf: u32, st: &VfsStat) {
        let p = buf as usize;
        self.mem_slice_mut()[p..p + 64].fill(0);
        self.write_u64(buf, 1);
        self.write_u64(buf + 8, st.ino);
        self.mem_slice_mut()[p + 16] = st.filetype;
        self.write_u64(buf + 24, st.nlink);
        self.write_u64(buf + 32, st.size);
        self.write_u64(buf + 40, st.mtime_ns);
        self.write_u64(buf + 48, st.mtime_ns);
        self.write_u64(buf + 56, st.mtime_ns);
    }
}

const WASI_EUNKNOWN: i32 = 79;

pub const CMD_BUF_CAP: usize = 32768;
const MAIN_STACK_TOP: i32 = 4 * 1024 * 1024;
const MAIN_MEMORY_BASE: i32 = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct PythonWorldSnapshot {
    pub mem_snap: Arc<CowMemBuffer>,
    pub kernel_snap: KernelState,
    pub globals_snap: wasmer_engine::MutableGlobalsSnapshot,
    pub cmd_buf_ptr: i32,
}

/// Multi-instance world checkpoint combining Mach CoW linear memory, deterministic WASIX VFS/dlopen
/// handle state, and `CHK-04` atomic [`wasmer_engine::InstanceGroupSnapshot`] (`[python, side_0..side_k]`
/// mutable globals + shared `__indirect_function_table` symbolic `FuncRef`s).
#[derive(Clone)]
pub struct MultiInstanceWorldSnapshot {
    pub mem_snap: Arc<CowMemBuffer>,
    pub kernel_snap: KernelState,
    pub group_snap: wasmer_engine::InstanceGroupSnapshot,
    pub cmd_buf_ptr: i32,
}

const WASI_PREVIEW1: &str = "wasi_snapshot_preview1";

// Extension modules share the current world's virtual RNG and file descriptors.
// Keep this namespace independent of env and do not forward other host imports.
fn side_wasi(base: &Imports) -> Imports {
    let mut allowed = Imports::new();
    for name in ["random_get", "fd_write"] {
        if let Some(function) = base.get_export(WASI_PREVIEW1, name) {
            allowed.define(WASI_PREVIEW1, name, function);
        }
    }
    allowed
}

#[derive(Clone)]
struct PoolEnvData {
    side_wasi: Imports,
    dylink_cache: SharedDylinkCache,
    tag_longjmp: Tag,
    tag_cpp: Tag,
    env_host_fns: BTreeMap<String, Function>,
}

/// Per-thread Store owning pre-built WASI host syscall trampolines once for thousands of worlds!
pub struct ThreadWorldPool {
    pub store: Store,
    pub module: Module,
    pub base_imports: Imports,
    pub dylink_cache: SharedDylinkCache,
    tag_longjmp: Tag,
    tag_cpp: Tag,
    env_host_fns: BTreeMap<String, Function>,
}

pub struct PooledPythonWorld {
    pub ctx_data: Arc<GuestCtx>,
    pub mem: MachCowSharedMemory,
    pub wasm_mem: Memory,
    pub table: Table,
    #[allow(dead_code)]
    pub stack_pointer: Global,
    pub fn_py_run: TypedFunction<i32, i32>,
    pub cmd_buf_ptr: i32,
    pub instance: Instance,
    pub side_instances: Vec<Instance>,
}

pub fn build_engine_and_module(wasm_path: &Path, cache_artifact: &Path) -> (Engine, Module, f64, f64) {
    build_configurable_engine_and_module(wasm_path, cache_artifact, false, false)
}

pub fn build_configurable_engine_and_module(
    wasm_path: &Path,
    cache_artifact: &Path,
    fuel_metering: bool,
    host_interrupts: bool,
) -> (Engine, Module, f64, f64) {
    let mut compiler = wasmer_compiler_cranelift::Cranelift::default();
    compiler.enable_fuel_metering(fuel_metering);
    compiler.enable_host_interrupts(host_interrupts);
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
    engine.set_tunables(
        BaseTunables::new()
            .with_memory_style(MemoryStyle::Dynamic {
                offset_guard_size: 0,
            })
            .with_wasm_stack_size(16 * 1024 * 1024),
    );

    if !cache_artifact.exists() {
        let wasm_bytes = fs::read(wasm_path).expect("read python313_unmodified.wasm");
        let tmp_store = Store::new(engine.clone());
        let compiled =
            Module::new(&tmp_store, &wasm_bytes).expect("compile python313_unmodified.wasm");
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

#[allow(clippy::too_many_arguments)]
fn do_path_open(
    c: &GuestCtx,
    dirfd: i32,
    path_p: i32,
    path_len: i32,
    oflags: i32,
    rights_base: i64,
    rights_inheriting: i64,
    fdflags: i32,
    cloexec: bool,
    out_fd_p: i32,
) -> i32 {
    let raw = c.read_str(path_p as u32, path_len as u32);
    let fd_res = {
        let mut k = c.kernel.lock().unwrap();
        let ts = k.virtual_clock_ns;
        k.vfs.path_open(
            dirfd,
            &raw,
            oflags as u16,
            rights_base as u64,
            rights_inheriting as u64,
            fdflags as u16,
            cloexec,
            ts,
        )
    };
    match fd_res {
        Ok(fd) => {
            c.write_u32(out_fd_p as u32, fd as u32);
            WASI_ESUCCESS
        }
        Err(errno) => errno,
    }
}

fn gather_iovs(c: &GuestCtx, iovs: i32, iovs_len: i32) -> Vec<u8> {
    let mut total_cap = 0usize;
    for i in 0..(iovs_len as u32) {
        total_cap += c.read_u32((iovs as u32) + i * 8 + 4) as usize;
    }
    let mut gathered = Vec::with_capacity(total_cap);
    for i in 0..(iovs_len as u32) {
        let base = c.read_u32((iovs as u32) + i * 8) as usize;
        let len = c.read_u32((iovs as u32) + i * 8 + 4) as usize;
        if len > 0 {
            gathered.extend_from_slice(&c.mem_slice()[base..base + len]);
        }
    }
    gathered
}

fn total_iov_capacity(c: &GuestCtx, iovs: i32, iovs_len: i32) -> usize {
    let mut cap = 0usize;
    for i in 0..(iovs_len as u32) {
        cap += c.read_u32((iovs as u32) + i * 8 + 4) as usize;
    }
    cap
}

fn scatter_iovs(c: &GuestCtx, iovs: i32, iovs_len: i32, data: &[u8]) -> usize {
    let mut off = 0usize;
    for i in 0..(iovs_len as u32) {
        let base = c.read_u32((iovs as u32) + i * 8) as usize;
        let len = c.read_u32((iovs as u32) + i * 8 + 4) as usize;
        if off >= data.len() || len == 0 {
            continue;
        }
        let take = len.min(data.len() - off);
        c.mem_slice_mut()[base..base + take].copy_from_slice(&data[off..off + take]);
        off += take;
        if off >= data.len() {
            break;
        }
    }
    off
}

impl ThreadWorldPool {
    /// Creates ONE shared host-syscall table on this thread's `Store`, reused across thousands of Python worlds!
    pub fn new(engine: &Engine, module: &Module) -> Self {
        Self::new_with_dylink(engine, module, SharedDylinkCache::new(engine))
    }

    /// Creates a `ThreadWorldPool` sharing an across-threads compiled `.so` `SharedDylinkCache`.
    pub fn new_with_dylink(
        engine: &Engine,
        module: &Module,
        dylink_cache: SharedDylinkCache,
    ) -> Self {
        let mut store = Store::new(engine.clone());
        let mut imports = Imports::new();
        let dummy_env = FunctionEnv::new(&mut store, ());

        let g_mem_base = Global::new(&mut store, Value::I32(MAIN_MEMORY_BASE)).unwrap();
        let g_tbl_base = Global::new(&mut store, Value::I32(1)).unwrap();
        imports.define("env", "__memory_base", g_mem_base);
        imports.define("env", "__table_base", g_tbl_base);

        let tag_longjmp = Tag::new(&mut store, vec![Type::I32]).unwrap();
        let tag_cpp = Tag::new(&mut store, vec![Type::I32]).unwrap();
        imports.define("env", "__c_longjmp", tag_longjmp.clone());
        imports.define("env", "__cpp_exception", tag_cpp.clone());

        let fn_zth = Function::new_typed(&mut store, || {});
        let fn_cxa = Function::new_typed(&mut store, |_a: i32, _b: i32, _c: i32| -> i32 { 0 });
        imports.define("env", "_ZTH5errno", fn_zth.clone());
        imports.define("env", "__cxa_thread_atexit_impl", fn_cxa.clone());
        let mut env_host_fns = BTreeMap::new();
        env_host_fns.insert("_ZTH5errno".to_string(), fn_zth);
        env_host_fns.insert("__cxa_thread_atexit_impl".to_string(), fn_cxa);

        let ns_p1 = WASI_PREVIEW1;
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
                let res = c.kernel.lock().unwrap().vfs.fd_fdstat_get(fd);
                match res {
                    Ok((ftype, fdflags, rb, ri)) => {
                        let p = buf as usize;
                        c.mem_slice_mut()[p..p + 24].fill(0);
                        c.mem_slice_mut()[p] = ftype;
                        c.write_u16((buf + 2) as u32, fdflags);
                        c.write_u64((buf + 8) as u32, rb);
                        c.write_u64((buf + 16) as u32, ri);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_fdstat_set_flags",
            Function::new_typed(&mut store, |fd: i32, fl: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_fdstat_set_flags(fd, fl as u16) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_fdstat_set_rights",
            Function::new_typed(&mut store, |fd: i32, rb: i64, ri: i64| -> i32 {
                let c = cur_ctx();
                match c
                    .kernel
                    .lock()
                    .unwrap()
                    .vfs
                    .fd_fdstat_set_rights(fd, rb as u64, ri as u64)
                {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_wx,
            "fd_fdflags_get",
            Function::new_typed(&mut store, |fd: i32, out_p: i32| -> i32 {
                let c = cur_ctx();
                let res = c.kernel.lock().unwrap().vfs.fd_cloexec_get(fd);
                match res {
                    Ok(ce) => {
                        c.write_u16(out_p as u32, u16::from(ce));
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_wx,
            "fd_fdflags_set",
            Function::new_typed(&mut store, |fd: i32, fl: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_cloexec_set(fd, (fl & 1) != 0) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_wx,
            "fd_dup",
            Function::new_typed(&mut store, |fd: i32, out_p: i32| -> i32 {
                let c = cur_ctx();
                let res = c.kernel.lock().unwrap().vfs.fd_dup(fd);
                match res {
                    Ok(new_fd) => {
                        c.write_u32(out_p as u32, new_fd as u32);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_wx,
            "fd_dup2",
            Function::new_typed(&mut store, |fd: i32, min_fd: i32, cloexec: i32, out_p: i32| -> i32 {
                let c = cur_ctx();
                let res = c.kernel.lock().unwrap().vfs.fd_dup_min(fd, min_fd, cloexec != 0);
                match res {
                    Ok(new_fd) => {
                        c.write_u32(out_p as u32, new_fd as u32);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_renumber",
            Function::new_typed(&mut store, |from: i32, to: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_renumber(from, to) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_filestat_get",
            Function::new_typed(&mut store, |fd: i32, buf: i32| -> i32 {
                let c = cur_ctx();
                let res = {
                    let k = c.kernel.lock().unwrap();
                    k.vfs.fd_filestat_get(fd, k.virtual_clock_ns)
                };
                match res {
                    Ok(st) => {
                        c.write_filestat(buf as u32, &st);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_filestat_set_size",
            Function::new_typed(&mut store, |fd: i32, size: i64| -> i32 {
                let Ok(new_sz) = u64::try_from(size) else {
                    return WASI_EINVAL;
                };
                let c = cur_ctx();
                let mut k = c.kernel.lock().unwrap();
                let ts = k.virtual_clock_ns;
                match k.vfs.fd_filestat_set_size(fd, new_sz, ts) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_allocate",
            Function::new_typed(&mut store, |fd: i32, offset: i64, len: i64| -> i32 {
                let (Ok(off), Ok(l)) = (u64::try_from(offset), u64::try_from(len)) else {
                    return WASI_EINVAL;
                };
                let c = cur_ctx();
                let mut k = c.kernel.lock().unwrap();
                let ts = k.virtual_clock_ns;
                match k.vfs.fd_allocate(fd, off, l, ts) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_advise",
            Function::new_typed(&mut store, |fd: i32, _off: i64, _len: i64, _adv: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_fdstat_get(fd) {
                    Ok(_) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_filestat_set_times",
            Function::new_typed(
                &mut store,
                |fd: i32, _atim: i64, mtim: i64, fst_flags: i32| -> i32 {
                    let c = cur_ctx();
                    let mut k = c.kernel.lock().unwrap();
                    let ts = if (fst_flags & 8) != 0 {
                        k.virtual_clock_ns
                    } else {
                        mtim.max(0) as u64
                    };
                    match k.vfs.fd_filestat_set_times(fd, ts) {
                        Ok(()) => WASI_ESUCCESS,
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_filestat_get",
            Function::new_typed(
                &mut store,
                |dirfd: i32, fl: i32, path_p: i32, path_len: i32, buf: i32| -> i32 {
                    let c = cur_ctx();
                    let raw = c.read_str(path_p as u32, path_len as u32);
                    let res = {
                        let k = c.kernel.lock().unwrap();
                        k.vfs
                            .path_filestat_get(dirfd, &raw, (fl & 1) != 0, k.virtual_clock_ns)
                    };
                    match res {
                        Ok((_vp, st)) => {
                            c.write_filestat(buf as u32, &st);
                            WASI_ESUCCESS
                        }
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_filestat_set_times",
            Function::new_typed(
                &mut store,
                |dirfd: i32, fl: i32, path_p: i32, path_len: i32, _atim: i64, _mtim: i64, _fst: i32| -> i32 {
                    let c = cur_ctx();
                    let raw = c.read_str(path_p as u32, path_len as u32);
                    let k = c.kernel.lock().unwrap();
                    match k
                        .vfs
                        .path_filestat_get(dirfd, &raw, (fl & 1) != 0, k.virtual_clock_ns)
                    {
                        Ok(_) => WASI_ESUCCESS,
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_open",
            Function::new_typed(
                &mut store,
                |dirfd: i32, _dfl: i32, path_p: i32, path_len: i32, oflags: i32, rb: i64, ri: i64, fdflags: i32, out_fd: i32| -> i32 {
                    do_path_open(
                        &cur_ctx(),
                        dirfd,
                        path_p,
                        path_len,
                        oflags,
                        rb,
                        ri,
                        fdflags,
                        false,
                        out_fd,
                    )
                },
            ),
        );
        imports.define(
            ns_wx,
            "path_open2",
            Function::new_typed(
                &mut store,
                |dirfd: i32, _dfl: i32, path_p: i32, path_len: i32, oflags: i32, rb: i64, ri: i64, fdflags: i32, ext: i32, out_fd: i32| -> i32 {
                    do_path_open(
                        &cur_ctx(),
                        dirfd,
                        path_p,
                        path_len,
                        oflags,
                        rb,
                        ri,
                        fdflags,
                        (ext & 1) != 0,
                        out_fd,
                    )
                },
            ),
        );
        imports.define(
            ns_p1,
            "fd_read",
            Function::new_typed(&mut store, |fd: i32, iovs: i32, iovs_len: i32, nread_p: i32| -> i32 {
                let c = cur_ctx();
                let cap = total_iov_capacity(&c, iovs, iovs_len);
                let res = c.kernel.lock().unwrap().vfs.fd_read_bytes(fd, cap);
                match res {
                    Ok(bytes) => {
                        let written = scatter_iovs(&c, iovs, iovs_len, &bytes);
                        c.write_u32(nread_p as u32, written as u32);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_pread",
            Function::new_typed(
                &mut store,
                |fd: i32, iovs: i32, iovs_len: i32, offset: i64, nread_p: i32| -> i32 {
                    let Ok(off_u64) = u64::try_from(offset) else {
                        return WASI_EINVAL;
                    };
                    let c = cur_ctx();
                    let cap = total_iov_capacity(&c, iovs, iovs_len);
                    let res = c.kernel.lock().unwrap().vfs.fd_pread_bytes(fd, off_u64, cap);
                    match res {
                        Ok(bytes) => {
                            let written = scatter_iovs(&c, iovs, iovs_len, &bytes);
                            c.write_u32(nread_p as u32, written as u32);
                            WASI_ESUCCESS
                        }
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "fd_write",
            Function::new_typed(&mut store, |fd: i32, iovs: i32, iovs_len: i32, nwritten_p: i32| -> i32 {
                let c = cur_ctx();
                let gathered = gather_iovs(&c, iovs, iovs_len);
                let res = {
                    let mut k = c.kernel.lock().unwrap();
                    let ts = k.virtual_clock_ns;
                    k.vfs.fd_write_bytes(fd, &gathered, ts)
                };
                match res {
                    Ok(n) => {
                        c.write_u32(nwritten_p as u32, n as u32);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_pwrite",
            Function::new_typed(
                &mut store,
                |fd: i32, iovs: i32, iovs_len: i32, offset: i64, nwritten_p: i32| -> i32 {
                    let Ok(off_u64) = u64::try_from(offset) else {
                        return WASI_EINVAL;
                    };
                    let c = cur_ctx();
                    let gathered = gather_iovs(&c, iovs, iovs_len);
                    let res = {
                        let mut k = c.kernel.lock().unwrap();
                        let ts = k.virtual_clock_ns;
                        k.vfs.fd_pwrite_bytes(fd, off_u64, &gathered, ts)
                    };
                    match res {
                        Ok(n) => {
                            c.write_u32(nwritten_p as u32, n as u32);
                            WASI_ESUCCESS
                        }
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "fd_seek",
            Function::new_typed(&mut store, |fd: i32, offset: i64, whence: i32, newoff_p: i32| -> i32 {
                let Ok(w) = u8::try_from(whence) else {
                    return WASI_EINVAL;
                };
                let c = cur_ctx();
                let res = c.kernel.lock().unwrap().vfs.fd_seek(fd, offset, w);
                match res {
                    Ok(new_off) => {
                        c.write_u64(newoff_p as u32, new_off);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_tell",
            Function::new_typed(&mut store, |fd: i32, out_p: i32| -> i32 {
                let c = cur_ctx();
                let res = c.kernel.lock().unwrap().vfs.fd_tell(fd);
                match res {
                    Ok(off) => {
                        c.write_u64(out_p as u32, off);
                        WASI_ESUCCESS
                    }
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_close",
            Function::new_typed(&mut store, |fd: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_close(fd) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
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
                    let entries = match c.kernel.lock().unwrap().vfs.fd_readdir(fd) {
                        Ok(list) => list,
                        Err(e) => return e,
                    };
                    let mut written = 0usize;
                    let cap = buf_len as usize;
                    for (idx, (name, ino, ftype)) in
                        entries.iter().enumerate().skip(cookie.max(0) as usize)
                    {
                        let nb = name.as_bytes();
                        let mut hdr = [0u8; 24];
                        hdr[0..8].copy_from_slice(&((idx + 1) as u64).to_le_bytes());
                        hdr[8..16].copy_from_slice(&ino.to_le_bytes());
                        hdr[16..20].copy_from_slice(&(nb.len() as u32).to_le_bytes());
                        hdr[20] = *ftype;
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
                let ts = k.virtual_clock_ns;
                match k.vfs.path_create_directory(dirfd, &raw, ts) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "path_remove_directory",
            Function::new_typed(&mut store, |dirfd: i32, path_p: i32, path_len: i32| -> i32 {
                let c = cur_ctx();
                let raw = c.read_str(path_p as u32, path_len as u32);
                let mut k = c.kernel.lock().unwrap();
                match k.vfs.path_remove_directory(dirfd, &raw) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "path_unlink_file",
            Function::new_typed(&mut store, |dirfd: i32, path_p: i32, path_len: i32| -> i32 {
                let c = cur_ctx();
                let raw = c.read_str(path_p as u32, path_len as u32);
                let mut k = c.kernel.lock().unwrap();
                match k.vfs.path_unlink_file(dirfd, &raw) {
                    Ok(()) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "path_rename",
            Function::new_typed(
                &mut store,
                |old_dirfd: i32, old_p: i32, old_l: i32, new_dirfd: i32, new_p: i32, new_l: i32| -> i32 {
                    let c = cur_ctx();
                    let old_raw = c.read_str(old_p as u32, old_l as u32);
                    let new_raw = c.read_str(new_p as u32, new_l as u32);
                    let mut k = c.kernel.lock().unwrap();
                    let ts = k.virtual_clock_ns;
                    match k.vfs.path_rename(old_dirfd, &old_raw, new_dirfd, &new_raw, ts) {
                        Ok(()) => WASI_ESUCCESS,
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_link",
            Function::new_typed(
                &mut store,
                |old_dirfd: i32, _old_fl: i32, old_p: i32, old_l: i32, new_dirfd: i32, new_p: i32, new_l: i32| -> i32 {
                    let c = cur_ctx();
                    let old_raw = c.read_str(old_p as u32, old_l as u32);
                    let new_raw = c.read_str(new_p as u32, new_l as u32);
                    let mut k = c.kernel.lock().unwrap();
                    let ts = k.virtual_clock_ns;
                    match k.vfs.path_link(old_dirfd, &old_raw, new_dirfd, &new_raw, ts) {
                        Ok(()) => WASI_ESUCCESS,
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_symlink",
            Function::new_typed(
                &mut store,
                |old_p: i32, old_l: i32, dirfd: i32, new_p: i32, new_l: i32| -> i32 {
                    let c = cur_ctx();
                    let target = c.read_str(old_p as u32, old_l as u32);
                    let link = c.read_str(new_p as u32, new_l as u32);
                    let mut k = c.kernel.lock().unwrap();
                    let ts = k.virtual_clock_ns;
                    match k.vfs.path_symlink(&target, dirfd, &link, ts) {
                        Ok(()) => WASI_ESUCCESS,
                        Err(e) => e,
                    }
                },
            ),
        );
        imports.define(
            ns_p1,
            "path_readlink",
            Function::new_typed(
                &mut store,
                |dirfd: i32, path_p: i32, path_len: i32, buf_p: i32, buf_len: i32, used_p: i32| -> i32 {
                    let c = cur_ctx();
                    let raw = c.read_str(path_p as u32, path_len as u32);
                    let res = c.kernel.lock().unwrap().vfs.path_readlink(dirfd, &raw);
                    match res {
                        Ok(target) => {
                            let tb = target.as_bytes();
                            let cap = buf_len.max(0) as usize;
                            let take = tb.len().min(cap);
                            if take > 0 {
                                c.mem_slice_mut()[buf_p as usize..buf_p as usize + take]
                                    .copy_from_slice(&tb[..take]);
                            }
                            c.write_u32(used_p as u32, take as u32);
                            WASI_ESUCCESS
                        }
                        Err(e) => e,
                    }
                },
            ),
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
            Function::new_typed(&mut store, |fd: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_fdstat_get(fd) {
                    Ok(_) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
        );
        imports.define(
            ns_p1,
            "fd_datasync",
            Function::new_typed(&mut store, |fd: i32| -> i32 {
                let c = cur_ctx();
                match c.kernel.lock().unwrap().vfs.fd_fdstat_get(fd) {
                    Ok(_) => WASI_ESUCCESS,
                    Err(e) => e,
                }
            }),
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

        let pool_fe = FunctionEnv::new(
            &mut store,
            PoolEnvData {
                side_wasi: side_wasi(&imports),
                dylink_cache: dylink_cache.clone(),
                tag_longjmp: tag_longjmp.clone(),
                tag_cpp: tag_cpp.clone(),
                env_host_fns: env_host_fns.clone(),
            },
        );

        let write_dl_err = |c: &GuestCtx, err_p: i32, err_len: i32, msg: &str| -> i32 {
            if err_p > 0 && err_len > 0 {
                let cap = (err_len as usize).saturating_sub(1);
                let mb = msg.as_bytes();
                let take = mb.len().min(cap);
                let dst = &mut c.mem_slice_mut()[err_p as usize..err_p as usize + take + 1];
                dst[..take].copy_from_slice(&mb[..take]);
                dst[take] = 0;
            }
            WASI_EUNKNOWN
        };

        imports.define(
            ns_wx,
            "dl_invalid_handle",
            Function::new_typed(&mut store, |handle: i32| -> i32 {
                if handle == 0 || handle == 1 {
                    return WASI_ESUCCESS;
                }
                let c = cur_ctx();
                let k = c.kernel.lock().unwrap();
                if handle >= 2 && ((handle - 2) as usize) < k.dl_handles.len() {
                    WASI_ESUCCESS
                } else {
                    WASI_ENOEXEC
                }
            }),
        );

        imports.define(
            ns_wx,
            "dlopen",
            Function::new_typed_with_env(
                &mut store,
                &pool_fe,
                move |mut fe: FunctionEnvMut<PoolEnvData>,
                      path_p: i32,
                      path_len: i32,
                      _flags: i32,
                      err_p: i32,
                      err_len: i32,
                      search_p: i32,
                      search_len: i32,
                      handle_out_p: i32|
                      -> Result<i32, RuntimeError> {
                    let c = cur_ctx();
                    if path_p == 0 {
                        // Handle 1 represents the main program (`graph[0]`), non-NULL in C!
                        c.write_u32(handle_out_p as u32, 1);
                        return Ok(WASI_ESUCCESS);
                    }
                    let raw_path = c.read_str(path_p as u32, path_len as u32);
                    if raw_path.is_empty() || raw_path.as_bytes().contains(&0) {
                        return Ok(write_dl_err(&c, err_p, err_len, "invalid dlopen path"));
                    }
                    let search_raw = if search_p != 0 && search_len > 0 {
                        c.read_str(search_p as u32, search_len as u32)
                    } else {
                        String::new()
                    };

                    // Resolve candidate VFS path and check if already loaded
                    let (vfs_path, wasm_bytes, prev_recs) = {
                        let k = c.kernel.lock().unwrap();
                        let mut candidates = Vec::new();
                        if raw_path.contains('/') {
                            candidates.push(k.normalize_path(&k.cwd, &raw_path));
                        } else {
                            for sp in search_raw
                                .split(':')
                                .filter(|s| !s.is_empty())
                                .chain(["/wheels", "/world", "/lib", "/usr/lib"])
                            {
                                candidates.push(k.normalize_path(sp, &raw_path));
                            }
                        }
                        let mut found: Option<(String, Arc<Vec<u8>>)> = None;
                        for cand in candidates {
                            if let Some(existing) =
                                k.dl_handles.iter().find(|r| r.vfs_path == cand)
                            {
                                let hid = existing.handle_id;
                                drop(k);
                                c.write_u32(handle_out_p as u32, hid);
                                return Ok(WASI_ESUCCESS);
                            }
                            if let Some(bytes) = k.get_file(&cand) {
                                found = Some((cand, bytes));
                                break;
                            }
                        }
                        let Some((vp, bytes)) = found else {
                            drop(k);
                            return Ok(write_dl_err(
                                &c,
                                err_p,
                                err_len,
                                &format!("dlopen: `{raw_path}` not found"),
                            ));
                        };
                        (vp, bytes, k.dl_handles.clone())
                    };

                    let pdata = fe.data().clone();
                    let (meta, side_mod) = match pdata
                        .dylink_cache
                        .get_or_compile(&vfs_path, &wasm_bytes)
                    {
                        Ok(pair) => pair,
                        Err(msg) => return Ok(write_dl_err(&c, err_p, err_len, &msg)),
                    };

                    let tbl = c.table.lock().unwrap().clone().unwrap();
                    let (wasm_mem, stack_pointer, main_inst, prev_sides) = {
                        let dh = c.dylink_handles.lock().unwrap();
                        let h = dh.as_ref().expect("dylink_handles initialized");
                        (
                            h.wasm_mem.clone(),
                            h.stack_pointer.clone(),
                            h.main_instance.clone(),
                            h.side_instances.clone(),
                        )
                    };

                    let fn_malloc = main_inst
                        .exports
                        .get_typed_function::<i32, i32>(&fe, "malloc")
                        .map_err(|e| RuntimeError::new(format!("dlopen malloc lookup: {e}")))?;

                    let align_m = (1i32 << meta.mem_align_p2.min(12)).max(64);
                    let alloc_sz = ((meta.mem_size as i32) + align_m + 32).max(128);
                    let raw_ptr = fn_malloc.call(&mut fe, alloc_sz)?;
                    let mem_base = (raw_ptr + (align_m - 1)) & !(align_m - 1);
                    if meta.mem_size > 0 {
                        let ms = meta.mem_size as usize;
                        c.mem_slice_mut()[mem_base as usize..mem_base as usize + ms].fill(0);
                    }

                    let cur_tbl_sz = tbl.size(&fe);
                    let align_t = 1u32 << meta.table_align_p2.min(16);
                    let table_base = (cur_tbl_sz + align_t - 1) & !(align_t - 1);
                    let reserve_t = (table_base - cur_tbl_sz) + meta.table_size;
                    if reserve_t > 0 {
                        tbl.grow(&mut fe, reserve_t, Value::FuncRef(None))?;
                    }

                    let main_tls_base = match main_inst
                        .exports
                        .get_global("__tls_base")
                        .ok()
                        .map(|g| g.get(&mut fe))
                    {
                        Some(Value::I32(v)) => v,
                        _ => 0,
                    };

                    let mut side_imports = pdata.side_wasi.clone();
                    let mut late_self_exports: Vec<(String, Arc<Mutex<Option<Function>>>)> =
                        Vec::new();
                    for imp in side_mod.imports() {
                        match (imp.module(), imp.name(), imp.ty()) {
                            (WASI_PREVIEW1, name, ExternType::Function(_))
                                if side_imports.exists(WASI_PREVIEW1, name) => {}
                            ("env", "memory", _) => {
                                side_imports.define("env", "memory", wasm_mem.clone());
                            }
                            ("env", "__indirect_function_table", _) => {
                                side_imports.define(
                                    "env",
                                    "__indirect_function_table",
                                    tbl.clone(),
                                );
                            }
                            ("env", "__memory_base", _) => {
                                let g = Global::new(&mut fe, Value::I32(mem_base)).unwrap();
                                side_imports.define("env", "__memory_base", g);
                            }
                            ("env", "__table_base", _) => {
                                let g =
                                    Global::new(&mut fe, Value::I32(table_base as i32)).unwrap();
                                side_imports.define("env", "__table_base", g);
                            }
                            ("env", "__stack_pointer", _) => {
                                side_imports.define(
                                    "env",
                                    "__stack_pointer",
                                    stack_pointer.clone(),
                                );
                            }
                            ("env", "__c_longjmp", _) => {
                                side_imports.define(
                                    "env",
                                    "__c_longjmp",
                                    pdata.tag_longjmp.clone(),
                                );
                            }
                            ("env", "__cpp_exception", _) => {
                                side_imports.define(
                                    "env",
                                    "__cpp_exception",
                                    pdata.tag_cpp.clone(),
                                );
                            }
                            ("env", fname, ExternType::Function(fty)) => {
                                if let Ok(f) = main_inst.exports.get_function(fname) {
                                    side_imports.define("env", fname, f.clone());
                                } else if let Some(f) = prev_sides
                                    .iter()
                                    .rev()
                                    .find_map(|s| s.exports.get_function(fname).ok())
                                {
                                    side_imports.define("env", fname, f.clone());
                                } else if let Some(f) = pdata.env_host_fns.get(fname) {
                                    side_imports.define("env", fname, f.clone());
                                } else if side_mod.exports().any(|e| e.name() == fname) {
                                    let cell: Arc<Mutex<Option<Function>>> =
                                        Arc::new(Mutex::new(None));
                                    let cell_fe = FunctionEnv::new(&mut fe, cell.clone());
                                    let late_fn = Function::new_with_env(
                                        &mut fe,
                                        &cell_fe,
                                        fty,
                                        |mut inner_fe: FunctionEnvMut<
                                            Arc<Mutex<Option<Function>>>,
                                        >,
                                         args: &[Value]| {
                                            let target = inner_fe
                                                .data()
                                                .lock()
                                                .unwrap()
                                                .clone()
                                                .expect("self-exported weak symbol bound");
                                            target.call(&mut inner_fe, args).map(|b| b.to_vec())
                                        },
                                    );
                                    late_self_exports.push((fname.to_string(), cell));
                                    side_imports.define("env", fname, late_fn);
                                } else {
                                    let ret_tys: Vec<Type> = fty.results().to_vec();
                                    let stub = Function::new(&mut fe, fty, move |_args| {
                                        Ok(ret_tys
                                            .iter()
                                            .map(|t| match t {
                                                Type::I32 => Value::I32(WASI_ENOSYS),
                                                Type::I64 => Value::I64(WASI_ENOSYS as i64),
                                                Type::F32 => Value::F32(0.0),
                                                Type::F64 => Value::F64(0.0),
                                                _ => Value::I32(0),
                                            })
                                            .collect())
                                    });
                                    side_imports.define("env", fname, stub);
                                }
                            }
                            ("GOT.mem", sname, _) => {
                                let resolved = if sname == "__stack_high" {
                                    MAIN_STACK_TOP
                                } else if sname == "__stack_low" {
                                    65536
                                } else if let Ok(g) = main_inst.exports.get_global(sname) {
                                    let Value::I32(off) = g.get(&mut fe) else {
                                        return Ok(write_dl_err(
                                            &c,
                                            err_p,
                                            err_len,
                                            "non-i32 GOT.mem global",
                                        ));
                                    };
                                    let base = if pdata
                                        .dylink_cache
                                        .main_tls_exports
                                        .contains(sname)
                                    {
                                        main_tls_base
                                    } else {
                                        MAIN_MEMORY_BASE
                                    };
                                    base + off
                                } else if let Some((s_idx, sg)) = prev_sides
                                    .iter()
                                    .enumerate()
                                    .rev()
                                    .find_map(|(i, s)| {
                                        s.exports.get_global(sname).ok().map(|g| (i, g))
                                    })
                                {
                                    let Value::I32(off) = sg.get(&mut fe) else {
                                        return Ok(write_dl_err(
                                            &c,
                                            err_p,
                                            err_len,
                                            "non-i32 side GOT.mem",
                                        ));
                                    };
                                    prev_recs[s_idx].mem_base + off
                                } else {
                                    return Ok(write_dl_err(
                                        &c,
                                        err_p,
                                        err_len,
                                        &format!("unresolved GOT.mem `{sname}`"),
                                    ));
                                };
                                let gm = Global::new_mut(&mut fe, Value::I32(resolved)).unwrap();
                                side_imports.define("GOT.mem", sname, gm);
                            }
                            ("GOT.func", sname, _) => {
                                let target_fn = if let Ok(f) = main_inst.exports.get_function(sname)
                                {
                                    f.clone()
                                } else if let Some(f) = prev_sides
                                    .iter()
                                    .rev()
                                    .find_map(|s| s.exports.get_function(sname).ok())
                                {
                                    f.clone()
                                } else if let Some(f) = pdata.env_host_fns.get(sname) {
                                    f.clone()
                                } else {
                                    return Ok(write_dl_err(
                                        &c,
                                        err_p,
                                        err_len,
                                        &format!("unresolved GOT.func `{sname}`"),
                                    ));
                                };
                                let slot = tbl.grow(&mut fe, 1, Value::FuncRef(Some(target_fn)))?;
                                let gf =
                                    Global::new_mut(&mut fe, Value::I32(slot as i32)).unwrap();
                                side_imports.define("GOT.func", sname, gf);
                            }
                            (m, n, _) => {
                                return Ok(write_dl_err(
                                    &c,
                                    err_p,
                                    err_len,
                                    &format!("unsupported side import `{m}`.`{n}`"),
                                ));
                            }
                        }
                    }

                    let side_inst = match Instance::new(&mut fe, &side_mod, &side_imports) {
                        Ok(inst) => inst,
                        Err(e) => {
                            return Ok(write_dl_err(
                                &c,
                                err_p,
                                err_len,
                                &format!("instantiate `{vfs_path}` failed: {e}"),
                            ));
                        }
                    };
                    let mut side_cells = Vec::with_capacity(late_self_exports.len());
                    for (fname, cell) in late_self_exports {
                        if let Ok(self_f) = side_inst.exports.get_function(&fname) {
                            *cell.lock().unwrap() = Some(self_f.clone());
                        }
                        side_cells.push(cell);
                    }

                    if let Ok(reloc) = side_inst
                        .exports
                        .get_typed_function::<(), ()>(&fe, "__wasm_apply_data_relocs")
                    {
                        reloc.call(&mut fe)?;
                    }

                    if let Ok(g_tls_base) = side_inst.exports.get_global("__tls_base") {
                        let tls_sz = match side_inst
                            .exports
                            .get_global("__tls_size")
                            .ok()
                            .map(|g| g.get(&mut fe))
                        {
                            Some(Value::I32(sz)) => sz,
                            _ => 0,
                        };
                        if tls_sz > 0 {
                            let raw_tls = fn_malloc.call(&mut fe, tls_sz + 64)?;
                            let aligned_tls = (raw_tls + 63) & !63;
                            c.mem_slice_mut()
                                [aligned_tls as usize..(aligned_tls + tls_sz) as usize]
                                .fill(0);
                            let _ = g_tls_base.set(&mut fe, Value::I32(aligned_tls));
                            if let Ok(init_tls) = side_inst
                                .exports
                                .get_typed_function::<i32, ()>(&fe, "__wasm_init_tls")
                            {
                                init_tls.call(&mut fe, aligned_tls)?;
                            }
                        } else {
                            let _ = g_tls_base.set(&mut fe, Value::I32(0));
                        }
                    }

                    if let Ok(ctors) = side_inst
                        .exports
                        .get_typed_function::<(), ()>(&fe, "__wasm_call_ctors")
                    {
                        ctors.call(&mut fe)?;
                    }

                    // Handle 1 is main (`graph[0]`); side modules start at handle 2 (`graph[1..]`).
                    let handle_id = (prev_recs.len() as u32) + 2;
                    {
                        let mut dh_guard = c.dylink_handles.lock().unwrap();
                        let dh = dh_guard.as_mut().unwrap();
                        dh.side_instances.push(side_inst);
                        dh.side_weak_cells.push(side_cells);
                    }
                    c.kernel.lock().unwrap().dl_handles.push(DylinkModRecord {
                        handle_id,
                        vfs_path,
                        mem_base,
                        table_base,
                        table_size: meta.table_size,
                        sym_slots: BTreeMap::new(),
                    });
                    c.write_u32(handle_out_p as u32, handle_id);
                    Ok(WASI_ESUCCESS)
                },
            ),
        );

        imports.define(
            ns_wx,
            "dlsym",
            Function::new_typed_with_env(
                &mut store,
                &pool_fe,
                move |mut fe: FunctionEnvMut<PoolEnvData>,
                      handle: i32,
                      name_p: i32,
                      name_len: i32,
                      err_p: i32,
                      err_len: i32,
                      out_addr_p: i32|
                      -> Result<i32, RuntimeError> {
                    let c = cur_ctx();
                    let sym_name = c.read_str(name_p as u32, name_len as u32);
                    if sym_name.is_empty() || sym_name.as_bytes().contains(&0) {
                        return Ok(write_dl_err(&c, err_p, err_len, "invalid dlsym name"));
                    }
                    let tbl = c.table.lock().unwrap().clone().unwrap();

                    if handle == 0 || handle == 1 {
                        let (main_inst, sides) = {
                            let dh = c.dylink_handles.lock().unwrap();
                            let h = dh.as_ref().unwrap();
                            (h.main_instance.clone(), h.side_instances.clone())
                        };
                        if let Ok(func) = main_inst.exports.get_function(&sym_name) {
                            let slot =
                                tbl.grow(&mut fe, 1, Value::FuncRef(Some(func.clone())))?;
                            c.write_u32(out_addr_p as u32, slot);
                            return Ok(WASI_ESUCCESS);
                        }
                        if let Ok(g) = main_inst.exports.get_global(&sym_name)
                            && let Value::I32(off) = g.get(&mut fe)
                        {
                            c.write_u32(out_addr_p as u32, (MAIN_MEMORY_BASE + off) as u32);
                            return Ok(WASI_ESUCCESS);
                        }
                        for s in &sides {
                            if let Ok(func) = s.exports.get_function(&sym_name) {
                                let slot =
                                    tbl.grow(&mut fe, 1, Value::FuncRef(Some(func.clone())))?;
                                c.write_u32(out_addr_p as u32, slot);
                                return Ok(WASI_ESUCCESS);
                            }
                        }
                        return Ok(write_dl_err(&c, err_p, err_len, "symbol not found"));
                    }

                    if handle < 2 {
                        return Ok(write_dl_err(&c, err_p, err_len, "invalid dlopen handle"));
                    }
                    let idx = (handle - 2) as usize;
                    let rec_mem_base = {
                        let k = c.kernel.lock().unwrap();
                        let Some(rec) = k.dl_handles.get(idx) else {
                            drop(k);
                            return Ok(write_dl_err(
                                &c,
                                err_p,
                                err_len,
                                "invalid or unwound dlopen handle",
                            ));
                        };
                        if let Some(&cached_slot) = rec.sym_slots.get(&sym_name) {
                            drop(k);
                            c.write_u32(out_addr_p as u32, cached_slot);
                            return Ok(WASI_ESUCCESS);
                        }
                        rec.mem_base
                    };

                    let side_inst = {
                        let dh = c.dylink_handles.lock().unwrap();
                        dh.as_ref().unwrap().side_instances[idx].clone()
                    };

                    if let Ok(func) = side_inst.exports.get_function(&sym_name) {
                        let slot = tbl.grow(&mut fe, 1, Value::FuncRef(Some(func.clone())))?;
                        c.kernel.lock().unwrap().dl_handles[idx]
                            .sym_slots
                            .insert(sym_name, slot);
                        c.write_u32(out_addr_p as u32, slot);
                        Ok(WASI_ESUCCESS)
                    } else if let Ok(g) = side_inst.exports.get_global(&sym_name) {
                        let Value::I32(off) = g.get(&mut fe) else {
                            return Ok(write_dl_err(&c, err_p, err_len, "non-i32 dlsym global"));
                        };
                        c.write_u32(out_addr_p as u32, (rec_mem_base + off) as u32);
                        Ok(WASI_ESUCCESS)
                    } else {
                        Ok(write_dl_err(
                            &c,
                            err_p,
                            err_len,
                            &format!("dlsym: `{sym_name}` not found"),
                        ))
                    }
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
            dylink_cache,
            tag_longjmp,
            tag_cpp,
            env_host_fns,
        }
    }

    fn make_instance_imports(
        &mut self,
        ctx_data: &Arc<GuestCtx>,
        host_mem: Memory,
    ) -> (Imports, Memory, Table, Global) {
        let mut imports = self.base_imports.clone();
        imports.define("env", "memory", host_mem.clone());

        let table_ty = TableType::new(Type::FuncRef, 12816, None);
        let table = Table::new(&mut self.store, table_ty, Value::FuncRef(None)).unwrap();
        *ctx_data.table.lock().unwrap() = Some(table.clone());
        imports.define("env", "__indirect_function_table", table.clone());

        let g_stack_ptr = Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).unwrap();
        let g_stack_high = Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).unwrap();
        let g_stack_low = Global::new_mut(&mut self.store, Value::I32(65536)).unwrap();
        let g_zth_errno = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();
        let g_cxa_atexit = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();

        imports.define("env", "__stack_pointer", g_stack_ptr.clone());
        imports.define("GOT.mem", "__stack_high", g_stack_high);
        imports.define("GOT.mem", "__stack_low", g_stack_low);
        imports.define("GOT.func", "_ZTH5errno", g_zth_errno);
        imports.define("GOT.func", "__cxa_thread_atexit_impl", g_cxa_atexit);

        (imports, host_mem, table, g_stack_ptr)
    }

    pub fn boot_golden_master(&mut self, base_fs: Arc<BaseMemFs>, seed: u64) -> PooledPythonWorld {
        self.boot_golden_master_with_quota(base_fs, seed, VfsResourceQuota::default())
    }

    pub fn boot_golden_master_with_quota(
        &mut self,
        base_fs: Arc<BaseMemFs>,
        seed: u64,
        quota: VfsResourceQuota,
    ) -> PooledPythonWorld {
        let (host_mem, mem) = Memory::new_cow(
            &mut self.store,
            MemoryType::new(mk_pages(320), Some(mk_pages(65536)), true).unwrap(),
            mk_pages(PY_MAX_PAGES),
        )
        .expect("create engine-native CowLinearMemory");
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(KernelState::new_with_quota(base_fs, seed, quota)),
            dylink_handles: Mutex::new(None),
        });
        let (imports, wasm_mem, table, stack_pointer) =
            self.make_instance_imports(&ctx_data, host_mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());

        let instance =
            Instance::new(&mut self.store, &self.module, &imports).expect("instantiate python313");
        *ctx_data.dylink_handles.lock().unwrap() = Some(DylinkWorldHandles {
            wasm_mem: wasm_mem.clone(),
            stack_pointer: stack_pointer.clone(),
            main_instance: instance.clone(),
            side_instances: Vec::new(),
            side_weak_cells: Vec::new(),
        });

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

        let side_instances = ctx_data
            .dylink_handles
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .side_instances
            .clone();

        PooledPythonWorld {
            ctx_data,
            mem,
            wasm_mem,
            table,
            stack_pointer,
            fn_py_run,
            cmd_buf_ptr,
            instance,
            side_instances,
        }
    }

    pub fn snapshot(&mut self, world: &PooledPythonWorld) -> PythonWorldSnapshot {
        let mem_snap = world.mem.snapshot_cow().expect("CowLinearMemory::snapshot_cow");
        let kernel_snap = world.ctx_data.kernel.lock().unwrap().clone();
        let globals_snap = world
            .instance
            .snapshot_mutable_globals(&self.store)
            .expect("CHK-02 snapshot_mutable_globals");
        PythonWorldSnapshot {
            mem_snap,
            kernel_snap,
            globals_snap,
            cmd_buf_ptr: world.cmd_buf_ptr,
        }
    }

    /// Captures an atomic `CHK-04` multi-instance checkpoint across `[python, side_0..side_k]`
    /// and the shared `__indirect_function_table`.
    pub fn snapshot_multi_instance(
        &self,
        world: &PooledPythonWorld,
    ) -> MultiInstanceWorldSnapshot {
        let mem_snap = world.mem.snapshot_cow().expect("CowLinearMemory::snapshot_cow");
        let kernel_snap = world.ctx_data.kernel.lock().unwrap().clone();
        assert_eq!(
            kernel_snap.dl_handles.len(),
            world.side_instances.len(),
            "dl_handles must align 1:1 with side_instances"
        );
        let mut group_refs: Vec<&Instance> = Vec::with_capacity(1 + world.side_instances.len());
        group_refs.push(&world.instance);
        for side in &world.side_instances {
            group_refs.push(side);
        }
        let group_snap =
            wasmer_engine::InstanceGroupSnapshot::capture(&self.store, &group_refs, &[&world.table])
                .expect("CHK-04 InstanceGroupSnapshot::capture");
        MultiInstanceWorldSnapshot {
            mem_snap,
            kernel_snap,
            group_snap,
            cmd_buf_ptr: world.cmd_buf_ptr,
        }
    }

    /// Fallible variant of [`Self::fork_world`] returning `Err(String)` when the store's
    /// configured `max_table_elements` budget rejects `Table::new` or `Instance::new`.
    pub fn try_fork_world(
        &mut self,
        snap: &PythonWorldSnapshot,
        seed_mix: u64,
    ) -> Result<PooledPythonWorld, String> {
        let init_pages = snap.mem_snap.used_pages().max(mk_pages(320));
        let (wasm_mem, mem) = Memory::new_cow(
            &mut self.store,
            MemoryType::new(init_pages, Some(mk_pages(65536)), true).unwrap(),
            mk_pages(PY_MAX_PAGES),
        )
        .map_err(|e| e.to_string())?;
        let mut kclone = snap.kernel_snap.clone();
        if seed_mix != 0 {
            kclone.rng_state ^= seed_mix;
        }
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(kclone),
            dylink_handles: Mutex::new(None),
        });

        let mut imports = self.base_imports.clone();
        imports.define("env", "memory", wasm_mem.clone());

        let table_ty = TableType::new(Type::FuncRef, 12816, None);
        let table = Table::new(&mut self.store, table_ty, Value::FuncRef(None))
            .map_err(|e| e.to_string())?;
        *ctx_data.table.lock().unwrap() = Some(table.clone());
        imports.define("env", "__indirect_function_table", table.clone());

        let stack_pointer =
            Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).map_err(|e| e.to_string())?;
        let g_stack_high =
            Global::new_mut(&mut self.store, Value::I32(MAIN_STACK_TOP)).map_err(|e| e.to_string())?;
        let g_stack_low =
            Global::new_mut(&mut self.store, Value::I32(65536)).map_err(|e| e.to_string())?;
        let g_zth_errno =
            Global::new_mut(&mut self.store, Value::I32(0)).map_err(|e| e.to_string())?;
        let g_cxa_atexit =
            Global::new_mut(&mut self.store, Value::I32(0)).map_err(|e| e.to_string())?;

        imports.define("env", "__stack_pointer", stack_pointer.clone());
        imports.define("GOT.mem", "__stack_high", g_stack_high);
        imports.define("GOT.mem", "__stack_low", g_stack_low);
        imports.define("GOT.func", "_ZTH5errno", g_zth_errno);
        imports.define("GOT.func", "__cxa_thread_atexit_impl", g_cxa_atexit);

        let _guard = ActiveCtxGuard::set(ctx_data.clone());
        let instance =
            Instance::new(&mut self.store, &self.module, &imports).map_err(|e| e.to_string())?;

        mem.rewind_from(&snap.mem_snap).map_err(|e| e.to_string())?;
        instance
            .restore_mutable_globals(&mut self.store, &snap.globals_snap)
            .map_err(|e| e.to_string())?;

        *ctx_data.dylink_handles.lock().unwrap() = Some(DylinkWorldHandles {
            wasm_mem: wasm_mem.clone(),
            stack_pointer: stack_pointer.clone(),
            main_instance: instance.clone(),
            side_instances: Vec::new(),
            side_weak_cells: Vec::new(),
        });

        let fn_py_run = instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .map_err(|e| e.to_string())?;

        Ok(PooledPythonWorld {
            ctx_data,
            mem,
            wasm_mem,
            table,
            stack_pointer,
            fn_py_run,
            cmd_buf_ptr: snap.cmd_buf_ptr,
            instance,
            side_instances: Vec::new(),
        })
    }

    /// Duplicates (`forks`) a brand-new, simultaneously resident live CPython 3.13 + SQLite 3.53 world
    /// inside this thread's `Store` in <1 ms via Hardware Copy-on-Write (`mach_vm_remap`) + `CHK-02`!
    pub fn fork_world(&mut self, snap: &PythonWorldSnapshot, seed_mix: u64) -> PooledPythonWorld {
        let init_pages = snap.mem_snap.used_pages().max(mk_pages(320));
        let (host_mem, mem) = Memory::new_cow(
            &mut self.store,
            MemoryType::new(init_pages, Some(mk_pages(65536)), true).unwrap(),
            mk_pages(PY_MAX_PAGES),
        )
        .expect("create engine-native CowLinearMemory");
        let mut kclone = snap.kernel_snap.clone();
        if seed_mix != 0 {
            kclone.rng_state ^= seed_mix;
        }
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(kclone),
            dylink_handles: Mutex::new(None),
        });
        let (imports, wasm_mem, table, stack_pointer) =
            self.make_instance_imports(&ctx_data, host_mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());

        let instance = Instance::new(&mut self.store, &self.module, &imports)
            .expect("instantiate forked python");

        // Replace data segments with exact Copy-on-Write live Python+SQLite heap (`0` bytes copied!)
        mem.rewind_from(&snap.mem_snap).expect("CowLinearMemory::rewind_from");
        // Restore ALL mutable Wasm globals (both imported and internal non-exported mimalloc TLS globals) via CHK-02!
        instance
            .restore_mutable_globals(&mut self.store, &snap.globals_snap)
            .expect("CHK-02 restore_mutable_globals on fork");

        *ctx_data.dylink_handles.lock().unwrap() = Some(DylinkWorldHandles {
            wasm_mem: wasm_mem.clone(),
            stack_pointer: stack_pointer.clone(),
            main_instance: instance.clone(),
            side_instances: Vec::new(),
            side_weak_cells: Vec::new(),
        });

        let fn_py_run = instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .unwrap();

        PooledPythonWorld {
            ctx_data,
            mem,
            wasm_mem,
            table,
            stack_pointer,
            fn_py_run,
            cmd_buf_ptr: snap.cmd_buf_ptr,
            instance,
            side_instances: Vec::new(),
        }
    }

    /// Forks a full multi-instance `CPython 3.13 + SQLite 3.53 + k dynamically loaded WASIX .so`
    /// world into `self.store` (even across threads or after the source `Store` was dropped!)
    /// using Hardware Copy-on-Write (`mach_vm_remap`) + `CHK-04` [`wasmer_engine::InstanceGroupSnapshot`].
    pub fn fork_multi_instance_world(
        &mut self,
        snap: &MultiInstanceWorldSnapshot,
        seed_mix: u64,
    ) -> PooledPythonWorld {
        let init_pages = snap.mem_snap.used_pages().max(mk_pages(320));
        let (host_mem, mem) = Memory::new_cow(
            &mut self.store,
            MemoryType::new(init_pages, Some(mk_pages(65536)), true).unwrap(),
            mk_pages(PY_MAX_PAGES),
        )
        .expect("create engine-native CowLinearMemory");
        let mut kclone = snap.kernel_snap.clone();
        if seed_mix != 0 {
            kclone.rng_state ^= seed_mix;
        }
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(kclone),
            dylink_handles: Mutex::new(None),
        });
        let (imports, wasm_mem, table, stack_pointer) =
            self.make_instance_imports(&ctx_data, host_mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());

        if let Some(tbl_snap) = snap.group_snap.tables().first() {
            let cur_sz = table.size(&self.store);
            if tbl_snap.table_size() > cur_sz {
                table
                    .grow(
                        &mut self.store,
                        tbl_snap.table_size() - cur_sz,
                        Value::FuncRef(None),
                    )
                    .expect("grow forked table to snapshot size");
            }
        }

        let main_instance = Instance::new(&mut self.store, &self.module, &imports)
            .expect("instantiate forked python");

        let mut side_instances: Vec<Instance> =
            Vec::with_capacity(snap.kernel_snap.dl_handles.len());
        let mut side_weak_cells: Vec<Vec<Arc<Mutex<Option<Function>>>>> =
            Vec::with_capacity(snap.kernel_snap.dl_handles.len());
        for rec in &snap.kernel_snap.dl_handles {
            let wasm_bytes = snap
                .kernel_snap
                .get_file(&rec.vfs_path)
                .expect("side module bytes in VFS");
            let (_meta, side_mod) = self
                .dylink_cache
                .get_or_compile(&rec.vfs_path, &wasm_bytes)
                .expect("compile/fetch side module for fork");

            let mut side_imports = side_wasi(&self.base_imports);
            let mut late_self_exports: Vec<(String, Arc<Mutex<Option<Function>>>)> = Vec::new();
            for imp in side_mod.imports() {
                match (imp.module(), imp.name(), imp.ty()) {
                    (WASI_PREVIEW1, name, ExternType::Function(_))
                        if side_imports.exists(WASI_PREVIEW1, name) => {}
                    ("env", "memory", _) => {
                        side_imports.define("env", "memory", wasm_mem.clone());
                    }
                    ("env", "__indirect_function_table", _) => {
                        side_imports.define("env", "__indirect_function_table", table.clone());
                    }
                    ("env", "__memory_base", _) => {
                        let g = Global::new(&mut self.store, Value::I32(rec.mem_base)).unwrap();
                        side_imports.define("env", "__memory_base", g);
                    }
                    ("env", "__table_base", _) => {
                        let g =
                            Global::new(&mut self.store, Value::I32(rec.table_base as i32)).unwrap();
                        side_imports.define("env", "__table_base", g);
                    }
                    ("env", "__stack_pointer", _) => {
                        side_imports.define("env", "__stack_pointer", stack_pointer.clone());
                    }
                    ("env", "__c_longjmp", _) => {
                        side_imports.define("env", "__c_longjmp", self.tag_longjmp.clone());
                    }
                    ("env", "__cpp_exception", _) => {
                        side_imports.define("env", "__cpp_exception", self.tag_cpp.clone());
                    }
                    ("env", fname, ExternType::Function(fty)) => {
                        if let Ok(f) = main_instance.exports.get_function(fname) {
                            side_imports.define("env", fname, f.clone());
                        } else if let Some(f) = side_instances
                            .iter()
                            .rev()
                            .find_map(|s| s.exports.get_function(fname).ok())
                        {
                            side_imports.define("env", fname, f.clone());
                        } else if let Some(f) = self.env_host_fns.get(fname) {
                            side_imports.define("env", fname, f.clone());
                        } else if side_mod.exports().any(|e| e.name() == fname) {
                            let cell: Arc<Mutex<Option<Function>>> = Arc::new(Mutex::new(None));
                            let cell_fe = FunctionEnv::new(&mut self.store, cell.clone());
                            let late_fn = Function::new_with_env(
                                &mut self.store,
                                &cell_fe,
                                fty,
                                |mut inner_fe: FunctionEnvMut<Arc<Mutex<Option<Function>>>>,
                                 args: &[Value]| {
                                    let target = inner_fe
                                        .data()
                                        .lock()
                                        .unwrap()
                                        .clone()
                                        .expect("self-exported weak symbol bound");
                                    target.call(&mut inner_fe, args).map(|b| b.to_vec())
                                },
                            );
                            late_self_exports.push((fname.to_string(), cell));
                            side_imports.define("env", fname, late_fn);
                        } else {
                            let ret_tys: Vec<Type> = fty.results().to_vec();
                            let stub = Function::new(&mut self.store, fty, move |_args| {
                                Ok(ret_tys
                                    .iter()
                                    .map(|t| match t {
                                        Type::I32 => Value::I32(WASI_ENOSYS),
                                        Type::I64 => Value::I64(WASI_ENOSYS as i64),
                                        Type::F32 => Value::F32(0.0),
                                        Type::F64 => Value::F64(0.0),
                                        _ => Value::I32(0),
                                    })
                                    .collect())
                            });
                            side_imports.define("env", fname, stub);
                        }
                    }
                    ("GOT.mem", sname, _) => {
                        let gm = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();
                        side_imports.define("GOT.mem", sname, gm);
                    }
                    ("GOT.func", sname, _) => {
                        let gf = Global::new_mut(&mut self.store, Value::I32(0)).unwrap();
                        side_imports.define("GOT.func", sname, gf);
                    }
                    (m, n, _) => panic!("unexpected side import `{m}`.`{n}` during fork"),
                }
            }

            let side_inst = Instance::new(&mut self.store, &side_mod, &side_imports)
                .expect("instantiate forked side module");
            let mut cells = Vec::with_capacity(late_self_exports.len());
            for (fname, cell) in late_self_exports {
                if let Ok(self_f) = side_inst.exports.get_function(&fname) {
                    *cell.lock().unwrap() = Some(self_f.clone());
                }
                cells.push(cell);
            }
            side_instances.push(side_inst);
            side_weak_cells.push(cells);
        }

        // 1. Overwrite linear memory with zero-copy Mach CoW snapshot (`0` bytes copied!)
        mem.rewind_from(&snap.mem_snap).expect("CowLinearMemory::rewind_from");

        // 2. Atomically restore ALL `1 + k` Instance mutable global sets (GOT.mem, GOT.func,
        //    __tls_base, mimalloc TLS, C/C++ side-module static globals) AND resolve ALL symbolic
        //    FuncRefs in `__indirect_function_table` via CHK-04!
        let mut group_refs: Vec<&Instance> = Vec::with_capacity(1 + side_instances.len());
        group_refs.push(&main_instance);
        for s in &side_instances {
            group_refs.push(s);
        }
        snap.group_snap
            .restore(&mut self.store, &group_refs, &[&table])
            .expect("CHK-04 InstanceGroupSnapshot::restore on fork");

        *ctx_data.dylink_handles.lock().unwrap() = Some(DylinkWorldHandles {
            wasm_mem: wasm_mem.clone(),
            stack_pointer: stack_pointer.clone(),
            main_instance: main_instance.clone(),
            side_instances: side_instances.clone(),
            side_weak_cells,
        });

        let fn_py_run = main_instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .unwrap();

        PooledPythonWorld {
            ctx_data,
            mem,
            wasm_mem,
            table,
            stack_pointer,
            fn_py_run,
            cmd_buf_ptr: snap.cmd_buf_ptr,
            instance: main_instance,
            side_instances,
        }
    }

    /// Rewinds `world` in-place to `snap` in ~30 microseconds using `CHK-02`!
    pub fn rewind(&mut self, world: &mut PooledPythonWorld, snap: &PythonWorldSnapshot) {
        world.mem.rewind_from(&snap.mem_snap).expect("CowLinearMemory::rewind_from");
        *world.ctx_data.kernel.lock().unwrap() = snap.kernel_snap.clone();
        world.cmd_buf_ptr = snap.cmd_buf_ptr;
        world
            .instance
            .restore_mutable_globals(&mut self.store, &snap.globals_snap)
            .expect("CHK-02 restore_mutable_globals on rewind");
    }

    /// Atomically rewinds a multi-instance `CPython 3.13 + SQLite 3.53 + WASIX .so` world in-place
    /// to `snap`, restoring all `1 + k` instance mutable global sets, truncating and restoring
    /// `__indirect_function_table`, and detaching any extra `.so` instances loaded via `dlopen`
    /// after `snap` was captured! Returns the count of unwound post-snapshot `.so` instances.
    pub fn rewind_multi_instance(
        &mut self,
        world: &mut PooledPythonWorld,
        snap: &MultiInstanceWorldSnapshot,
    ) -> usize {
        world.mem.rewind_from(&snap.mem_snap).expect("CowLinearMemory::rewind_from");
        *world.ctx_data.kernel.lock().unwrap() = snap.kernel_snap.clone();
        world.cmd_buf_ptr = snap.cmd_buf_ptr;

        let mut active_group = Vec::with_capacity(1 + world.side_instances.len());
        active_group.push(world.instance.clone());
        active_group.append(&mut world.side_instances);

        let unwound = snap
            .group_snap
            .restore_and_unwind_extra(&mut self.store, &mut active_group, &[&world.table])
            .expect("CHK-04 InstanceGroupSnapshot::restore_and_unwind_extra on rewind");

        let mut iter = active_group.into_iter();
        world.instance = iter.next().expect("main python instance");
        world.side_instances = iter.collect();
        if let Some(dh) = world.ctx_data.dylink_handles.lock().unwrap().as_mut() {
            let keep = world.side_instances.len();
            if dh.side_weak_cells.len() > keep {
                for group in dh.side_weak_cells.drain(keep..) {
                    for cell in group {
                        *cell.lock().unwrap() = None;
                    }
                }
            }
            dh.side_instances = world.side_instances.clone();
        }
        if unwound > 0 {
            let _ = self.store.reclaim();
        }
        unwound
    }

    pub fn exec_python(&mut self, world: &mut PooledPythonWorld, code: &str) -> (i32, String) {
        self.try_exec_python(world, code)
            .expect("PyRun_SimpleString trap")
    }

    pub fn try_exec_python(
        &mut self,
        world: &mut PooledPythonWorld,
        code: &str,
    ) -> Result<(i32, String), RuntimeError> {
        let bytes = code.as_bytes();
        assert!(bytes.len() + 1 < CMD_BUF_CAP);
        {
            let mut k = world.ctx_data.kernel.lock().unwrap();
            k.vfs.stdout_buf.clear();
            k.vfs.stderr_buf.clear();
            drop(k);
            let dst = &mut world.ctx_data.mem_slice_mut()
                [world.cmd_buf_ptr as usize..world.cmd_buf_ptr as usize + bytes.len() + 1];
            dst[..bytes.len()].copy_from_slice(bytes);
            dst[bytes.len()] = 0;
        }
        let _guard = ActiveCtxGuard::set(world.ctx_data.clone());
        let rc = world.fn_py_run.call(&mut self.store, world.cmd_buf_ptr)?;
        if let Some(dh) = world.ctx_data.dylink_handles.lock().unwrap().as_ref()
            && dh.side_instances.len() != world.side_instances.len()
        {
            world.side_instances = dh.side_instances.clone();
        }
        let mut k = world.ctx_data.kernel.lock().unwrap();
        let mut out = String::from_utf8_lossy(&k.vfs.stdout_buf).to_string();
        if rc != 0 && !k.vfs.stderr_buf.is_empty() {
            out.push_str("\nSTDERR: ");
            out.push_str(&String::from_utf8_lossy(&k.vfs.stderr_buf));
        }
        k.vfs.stdout_buf.clear();
        k.vfs.stderr_buf.clear();
        Ok((rc, out))
    }

    /// Converts this single-world pool + initialized [`PooledPythonWorld`] into an engine-native
    /// [`PyWorldExecutor`] powered directly by [`wasmer_engine::WorldExecutor`] and
    /// [`wasmer_engine::WorldSlot`] (`ENG-15` / `ENG-02`).
    pub fn into_world_executor(self, world: PooledPythonWorld) -> PyWorldExecutor {
        let executor = WorldExecutor::new(
            self.store,
            world.wasm_mem,
            world.instance,
            world.side_instances,
            vec![world.table],
        )
        .expect("build wasmer_engine::WorldExecutor");
        PyWorldExecutor {
            side_wasi: side_wasi(&self.base_imports),
            executor,
            ctx_data: world.ctx_data,
            stack_pointer: world.stack_pointer,
            fn_py_run: world.fn_py_run,
            cmd_buf_ptr: world.cmd_buf_ptr,
            dylink_cache: self.dylink_cache,
            tag_longjmp: self.tag_longjmp,
            tag_cpp: self.tag_cpp,
            env_host_fns: self.env_host_fns,
        }
    }

    /// Instantiates a blank, uninitialized [`PyWorldExecutor`] (zero `Py_InitializeEx`, zero
    /// `_start`, zero Python `import` execution!) ready to cold-mount a persistent `.wchk`
    /// pre-initialized runtime image (`ENG-08` / `CHK-13`) directly from disk.
    pub fn into_blank_world_executor(mut self, base_fs: Arc<BaseMemFs>) -> PyWorldExecutor {
        let (host_mem, mem) = Memory::new_cow(
            &mut self.store,
            MemoryType::new(mk_pages(320), Some(mk_pages(65536)), true).unwrap(),
            mk_pages(PY_MAX_PAGES),
        )
        .expect("create blank CowLinearMemory");
        let ctx_data = Arc::new(GuestCtx {
            mem: mem.clone(),
            table: Mutex::new(None),
            kernel: Mutex::new(KernelState::new(base_fs, 0)),
            dylink_handles: Mutex::new(None),
        });
        let (imports, wasm_mem, table, stack_pointer) =
            self.make_instance_imports(&ctx_data, host_mem);
        let _guard = ActiveCtxGuard::set(ctx_data.clone());
        let main_instance = Instance::new(&mut self.store, &self.module, &imports)
            .expect("instantiate blank main python instance");
        *ctx_data.dylink_handles.lock().unwrap() = Some(DylinkWorldHandles {
            wasm_mem: wasm_mem.clone(),
            stack_pointer: stack_pointer.clone(),
            main_instance: main_instance.clone(),
            side_instances: Vec::new(),
            side_weak_cells: Vec::new(),
        });
        let fn_py_run = main_instance
            .exports
            .get_typed_function::<i32, i32>(&self.store, "PyRun_SimpleString")
            .expect("resolve PyRun_SimpleString");
        let executor = WorldExecutor::new(
            self.store,
            wasm_mem,
            main_instance,
            Vec::new(),
            vec![table],
        )
        .expect("build blank WorldExecutor");
        PyWorldExecutor {
            side_wasi: side_wasi(&self.base_imports),
            executor,
            ctx_data,
            stack_pointer,
            fn_py_run,
            cmd_buf_ptr: 0,
            dylink_cache: self.dylink_cache,
            tag_longjmp: self.tag_longjmp,
            tag_cpp: self.tag_cpp,
            env_host_fns: self.env_host_fns,
        }
    }
}

/// Per-world embedder payload stored inside [`wasmer_engine::WorldSlot<PySlotContext>`].
#[derive(Clone)]
pub struct PySlotContext {
    pub kernel: KernelState,
    pub cmd_buf_ptr: i32,
}

impl PySlotContext {
    /// Deterministic binary serialization of per-world WASIX kernel state (`overlay` VFS files,
    /// directories, and tombstones; open file descriptor seek offsets and flags; virtual clock;
    /// deterministic PRNG state; environment variables; and all `dlopen` relocation records)
    /// for persistent `.wchk` runtime images (`ENG-08` / `CHK-13`) and `.wdlt` incremental deltas
    /// (`CHK-14`).
    pub fn encode(&self) -> Result<Vec<u8>, String> {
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
            let len = u32::try_from(b.len()).map_err(|_| "byte field exceeds u32".to_string())?;
            put_u32(out, len);
            out.extend_from_slice(b);
            Ok(())
        }
        fn put_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
            put_bytes(out, s.as_bytes())
        }

        let k = &self.kernel;
        let vfs_bytes = k.vfs.encode()?;
        let mut out = Vec::with_capacity(512 + vfs_bytes.len());
        out.extend_from_slice(b"PYKCTX02");
        put_i32(&mut out, self.cmd_buf_ptr);
        put_str(&mut out, &k.cwd)?;
        put_u64(&mut out, k.virtual_clock_ns);
        put_u64(&mut out, k.rng_state);

        let env_len = u32::try_from(k.env_vars.len()).map_err(|_| "env_vars overflow")?;
        put_u32(&mut out, env_len);
        for ev in &k.env_vars {
            put_bytes(&mut out, ev)?;
        }

        put_bytes(&mut out, &vfs_bytes)?;

        let dl_len = u32::try_from(k.dl_handles.len()).map_err(|_| "dl_handles overflow")?;
        put_u32(&mut out, dl_len);
        for rec in &k.dl_handles {
            put_u32(&mut out, rec.handle_id);
            put_str(&mut out, &rec.vfs_path)?;
            put_i32(&mut out, rec.mem_base);
            put_u32(&mut out, rec.table_base);
            put_u32(&mut out, rec.table_size);
            let sym_len =
                u32::try_from(rec.sym_slots.len()).map_err(|_| "sym_slots overflow")?;
            put_u32(&mut out, sym_len);
            for (sname, &slot_idx) in &rec.sym_slots {
                put_str(&mut out, sname)?;
                put_u32(&mut out, slot_idx);
            }
        }
        Ok(out)
    }

    /// Reconstructs [`PySlotContext`] from bytes produced by [`Self::encode`], re-attaching the
    /// shared read-only `base_fs` in `O(1)`.
    pub fn decode(base_fs: Arc<BaseMemFs>, bytes: &[u8]) -> Result<Self, String> {
        let mut pos = 0usize;
        let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
            if pos.checked_add(n).is_none_or(|end| end > bytes.len()) {
                return Err("truncated PySlotContext stream".to_string());
            }
            let s = &bytes[*pos..*pos + n];
            *pos += n;
            Ok(s)
        };
        let get_u32 = |pos: &mut usize| -> Result<u32, String> {
            Ok(u32::from_le_bytes(take(pos, 4)?.try_into().unwrap()))
        };
        let get_i32 = |pos: &mut usize| -> Result<i32, String> {
            Ok(i32::from_le_bytes(take(pos, 4)?.try_into().unwrap()))
        };
        let get_u64 = |pos: &mut usize| -> Result<u64, String> {
            Ok(u64::from_le_bytes(take(pos, 8)?.try_into().unwrap()))
        };
        let get_bytes = |pos: &mut usize| -> Result<Vec<u8>, String> {
            let len = get_u32(pos)? as usize;
            Ok(take(pos, len)?.to_vec())
        };
        let get_str = |pos: &mut usize| -> Result<String, String> {
            let len = get_u32(pos)? as usize;
            std::str::from_utf8(take(pos, len)?)
                .map(|s| s.to_string())
                .map_err(|e| format!("invalid UTF-8 in PySlotContext: {e}"))
        };

        if take(&mut pos, 8)? != b"PYKCTX02" {
            return Err("invalid PySlotContext magic".to_string());
        }
        let cmd_buf_ptr = get_i32(&mut pos)?;
        let cwd = get_str(&mut pos)?;
        let virtual_clock_ns = get_u64(&mut pos)?;
        let rng_state = get_u64(&mut pos)?;

        let env_len = get_u32(&mut pos)? as usize;
        if env_len > 16_384 {
            return Err("PySlotContext env_vars count exceeds cap".to_string());
        }
        let mut env_vars = Vec::with_capacity(env_len);
        for _ in 0..env_len {
            env_vars.push(get_bytes(&mut pos)?);
        }

        let vfs_bytes = get_bytes(&mut pos)?;
        let vfs = CowOverlayVfs::decode(Arc::clone(&base_fs), &vfs_bytes)?;

        let dl_len = get_u32(&mut pos)? as usize;
        if dl_len > 4_096 {
            return Err("PySlotContext dl_handles count exceeds cap".to_string());
        }
        let mut dl_handles = Vec::with_capacity(dl_len);
        for _ in 0..dl_len {
            let handle_id = get_u32(&mut pos)?;
            let vfs_path = get_str(&mut pos)?;
            let mem_base = get_i32(&mut pos)?;
            let table_base = get_u32(&mut pos)?;
            let table_size = get_u32(&mut pos)?;
            let sym_len = get_u32(&mut pos)? as usize;
            if sym_len > 262_144 {
                return Err("PySlotContext sym_slots count exceeds cap".to_string());
            }
            let mut sym_slots = BTreeMap::new();
            for _ in 0..sym_len {
                let sname = get_str(&mut pos)?;
                let slot_idx = get_u32(&mut pos)?;
                sym_slots.insert(sname, slot_idx);
            }
            dl_handles.push(DylinkModRecord {
                handle_id,
                vfs_path,
                mem_base,
                table_base,
                table_size,
                sym_slots,
            });
        }

        if pos != bytes.len() {
            return Err(format!(
                "PySlotContext has {} unexpected trailing bytes",
                bytes.len() - pos
            ));
        }

        Ok(Self {
            kernel: KernelState {
                base_fs,
                vfs,
                cwd,
                virtual_clock_ns,
                rng_state,
                env_vars,
                dl_handles,
            },
            cmd_buf_ptr,
        })
    }
}

/// Engine-native [`wasmer_engine::WorldExecutor`] wrapper multiplexing thousands of single-module
/// or multi-instance (`CPython 3.13 + NumPy + scikit-learn + SciPy + SQLite`) [`WorldSlot`]s
/// onto a single warm executor (`ENG-15` / `ENG-02`).
pub struct PyWorldExecutor {
    side_wasi: Imports,
    pub executor: WorldExecutor,
    pub ctx_data: Arc<GuestCtx>,
    pub stack_pointer: Global,
    pub fn_py_run: TypedFunction<i32, i32>,
    pub cmd_buf_ptr: i32,
    pub dylink_cache: SharedDylinkCache,
    tag_longjmp: Tag,
    tag_cpp: Tag,
    env_host_fns: BTreeMap<String, Function>,
}

impl PyWorldExecutor {
    /// Captures the currently mounted world into an engine-native [`WorldSlot<PySlotContext>`].
    pub fn checkpoint_slot(&self) -> WorldSlot<PySlotContext> {
        let kernel = self.ctx_data.kernel.lock().unwrap().clone();
        self.executor
            .checkpoint_slot(PySlotContext {
                kernel,
                cmd_buf_ptr: self.cmd_buf_ptr,
            })
            .expect("WorldExecutor::checkpoint_slot")
    }

    /// Mounts `slot` onto this warm [`WorldExecutor`], automatically unwinding extra `dlopen`ed
    /// `.so` modules or instantiating missing `.so` modules on demand (`(unwound, loaded)`).
    pub fn mount_slot(&mut self, slot: &WorldSlot<PySlotContext>) -> (usize, usize) {
        let dylink_cache = &self.dylink_cache;
        let stack_pointer = &self.stack_pointer;
        let tag_longjmp = &self.tag_longjmp;
        let tag_cpp = &self.tag_cpp;
        let env_host_fns = &self.env_host_fns;
        let allowed_wasi = &self.side_wasi;
        let _guard = ActiveCtxGuard::set(self.ctx_data.clone());

        // Drop external `dylink_handles` clones & weak-symbol self-reference cells for any trailing
        // side modules about to be unwound so `Store::reclaim()` frees their `VMInstance`s cleanly.
        let target_sides = slot.instance_count().saturating_sub(1);
        {
            let mut dh_guard = self.ctx_data.dylink_handles.lock().unwrap();
            if let Some(dh) = dh_guard.as_mut() {
                if dh.side_instances.len() > target_sides {
                    dh.side_instances.truncate(target_sides);
                }
                if dh.side_weak_cells.len() > target_sides {
                    for group in dh.side_weak_cells.drain(target_sides..) {
                        for cell in group {
                            *cell.lock().unwrap() = None;
                        }
                    }
                }
            }
        }
        let mut newly_created_weak_cells: Vec<(usize, Vec<Arc<Mutex<Option<Function>>>>)> =
            Vec::new();

        let (unwound, loaded) = self
            .executor
            .mount_slot_with_loader(
                slot,
                |store, main_inst, loaded_sides, wasm_mem, tables, py_ctx, side_idx, expected_mod| {
                    let rec = &py_ctx.kernel.dl_handles[side_idx];
                    let side_mod = if let Some(m) = expected_mod {
                        m.clone()
                    } else if let Some(cached_m) =
                        dylink_cache.try_load_cached_module(&rec.vfs_path)
                    {
                        cached_m
                    } else {
                        let wasm_bytes = py_ctx
                            .kernel
                            .get_file(&rec.vfs_path)
                            .ok_or_else(|| format!("missing side module `{}` in VFS", rec.vfs_path))?;
                        dylink_cache
                            .get_or_compile(&rec.vfs_path, &wasm_bytes)?
                            .1
                    };

                    let mut side_imports = allowed_wasi.clone();
                    let mut late_self_exports: Vec<(String, Arc<Mutex<Option<Function>>>)> =
                        Vec::new();
                    for imp in side_mod.imports() {
                        match (imp.module(), imp.name(), imp.ty()) {
                            (WASI_PREVIEW1, name, ExternType::Function(_))
                                if side_imports.exists(WASI_PREVIEW1, name) => {}
                            ("env", "memory", _) => {
                                side_imports.define("env", "memory", wasm_mem.clone());
                            }
                            ("env", "__indirect_function_table", _) => {
                                side_imports.define(
                                    "env",
                                    "__indirect_function_table",
                                    tables[0].clone(),
                                );
                            }
                            ("env", "__memory_base", _) => {
                                let g = Global::new(store, Value::I32(rec.mem_base))
                                    .map_err(|e| e.to_string())?;
                                side_imports.define("env", "__memory_base", g);
                            }
                            ("env", "__table_base", _) => {
                                let g = Global::new(store, Value::I32(rec.table_base as i32))
                                    .map_err(|e| e.to_string())?;
                                side_imports.define("env", "__table_base", g);
                            }
                            ("env", "__stack_pointer", _) => {
                                side_imports.define(
                                    "env",
                                    "__stack_pointer",
                                    stack_pointer.clone(),
                                );
                            }
                            ("env", "__c_longjmp", _) => {
                                side_imports.define("env", "__c_longjmp", tag_longjmp.clone());
                            }
                            ("env", "__cpp_exception", _) => {
                                side_imports.define("env", "__cpp_exception", tag_cpp.clone());
                            }
                            ("env", fname, ExternType::Function(fty)) => {
                                if let Ok(f) = main_inst.exports.get_function(fname) {
                                    side_imports.define("env", fname, f.clone());
                                } else if let Some(f) = loaded_sides
                                    .iter()
                                    .rev()
                                    .find_map(|s| s.exports.get_function(fname).ok())
                                {
                                    side_imports.define("env", fname, f.clone());
                                } else if let Some(f) = env_host_fns.get(fname) {
                                    side_imports.define("env", fname, f.clone());
                                } else if side_mod.exports().any(|e| e.name() == fname) {
                                    let cell: Arc<Mutex<Option<Function>>> =
                                        Arc::new(Mutex::new(None));
                                    let cell_fe = FunctionEnv::new(store, cell.clone());
                                    let late_fn = Function::new_with_env(
                                        store,
                                        &cell_fe,
                                        fty,
                                        |mut inner_fe: FunctionEnvMut<
                                            Arc<Mutex<Option<Function>>>,
                                        >,
                                         args: &[Value]| {
                                            let target = inner_fe
                                                .data()
                                                .lock()
                                                .unwrap()
                                                .clone()
                                                .expect("self-exported weak symbol bound");
                                            target.call(&mut inner_fe, args).map(|b| b.to_vec())
                                        },
                                    );
                                    late_self_exports.push((fname.to_string(), cell));
                                    side_imports.define("env", fname, late_fn);
                                } else {
                                    let ret_tys: Vec<Type> = fty.results().to_vec();
                                    let stub = Function::new(store, fty, move |_args| {
                                        Ok(ret_tys
                                            .iter()
                                            .map(|t| match t {
                                                Type::I32 => Value::I32(WASI_ENOSYS),
                                                Type::I64 => Value::I64(WASI_ENOSYS as i64),
                                                Type::F32 => Value::F32(0.0),
                                                Type::F64 => Value::F64(0.0),
                                                _ => Value::I32(0),
                                            })
                                            .collect())
                                    });
                                    side_imports.define("env", fname, stub);
                                }
                            }
                            ("GOT.mem", sname, _) => {
                                let gm = Global::new_mut(store, Value::I32(0))
                                    .map_err(|e| e.to_string())?;
                                side_imports.define("GOT.mem", sname, gm);
                            }
                            ("GOT.func", sname, _) => {
                                let gf = Global::new_mut(store, Value::I32(0))
                                    .map_err(|e| e.to_string())?;
                                side_imports.define("GOT.func", sname, gf);
                            }
                            (m, n, _) => {
                                return Err(format!("unexpected side import `{m}`.`{n}`"));
                            }
                        }
                    }

                    let side_inst = Instance::new(store, &side_mod, &side_imports)
                        .map_err(|e| format!("instantiate side module `{}`: {e}", rec.vfs_path))?;
                    let mut cells = Vec::with_capacity(late_self_exports.len());
                    for (fname, cell) in late_self_exports {
                        if let Ok(self_f) = side_inst.exports.get_function(&fname) {
                            *cell.lock().unwrap() = Some(self_f.clone());
                        }
                        cells.push(cell);
                    }
                    newly_created_weak_cells.push((side_idx, cells));
                    Ok(side_inst)
                },
            )
            .expect("WorldExecutor::mount_slot_with_loader");

        *self.ctx_data.kernel.lock().unwrap() = slot.context().kernel.clone();
        self.cmd_buf_ptr = slot.context().cmd_buf_ptr;
        if let Some(dh) = self.ctx_data.dylink_handles.lock().unwrap().as_mut() {
            dh.side_instances = self.executor.side_instances().to_vec();
            for (side_idx, cells) in newly_created_weak_cells {
                if dh.side_weak_cells.len() > side_idx {
                    for old in dh.side_weak_cells.drain(side_idx..) {
                        for c in old {
                            *c.lock().unwrap() = None;
                        }
                    }
                }
                dh.side_weak_cells.push(cells);
            }
        }
        if unwound > 0 {
            let _ = self.executor.store_mut().reclaim();
        }
        (unwound, loaded)
    }

    /// Executes guest Python inside the currently mounted world slot, automatically syncing any
    /// newly `dlopen`ed side-module [`Instance`]s back into `self.executor`.
    pub fn exec_python(&mut self, code: &str) -> (i32, String) {
        let bytes = code.as_bytes();
        assert!(bytes.len() + 1 < CMD_BUF_CAP);
        {
            let mut k = self.ctx_data.kernel.lock().unwrap();
            k.vfs.stdout_buf.clear();
            k.vfs.stderr_buf.clear();
            drop(k);
            let dst = &mut self.ctx_data.mem_slice_mut()
                [self.cmd_buf_ptr as usize..self.cmd_buf_ptr as usize + bytes.len() + 1];
            dst[..bytes.len()].copy_from_slice(bytes);
            dst[bytes.len()] = 0;
        }
        let _guard = ActiveCtxGuard::set(self.ctx_data.clone());
        let rc = self
            .fn_py_run
            .call(self.executor.store_mut(), self.cmd_buf_ptr)
            .expect("PyRun_SimpleString trap");
        let new_sides_opt = {
            let dh = self.ctx_data.dylink_handles.lock().unwrap();
            if let Some(h) = dh.as_ref()
                && h.side_instances.len() != self.executor.side_instances().len()
            {
                Some(h.side_instances.clone())
            } else {
                None
            }
        };
        if let Some(new_sides) = new_sides_opt {
            self.executor
                .sync_side_instances(new_sides)
                .expect("sync dlopen side_instances into WorldExecutor");
        }
        let mut k = self.ctx_data.kernel.lock().unwrap();
        let mut out = String::from_utf8_lossy(&k.vfs.stdout_buf).to_string();
        if rc != 0 && !k.vfs.stderr_buf.is_empty() {
            out.push_str("\nSTDERR: ");
            out.push_str(&String::from_utf8_lossy(&k.vfs.stderr_buf));
        }
        k.vfs.stdout_buf.clear();
        k.vfs.stderr_buf.clear();
        (rc, out)
    }
}
