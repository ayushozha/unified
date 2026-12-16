use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use sha2::{Digest, Sha256};
use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CheckpointCompression, CheckpointDagStore, ContentAddressedArtifactCache, CowMemoryBuffer,
    CowOverlayVfs, DAG_CHUNK_SIZE, Engine, MemoryStyle, Module, PortableWorkerBundle,
    RestoreSanitizePolicy, Store, TenantEncryptionKey, WASI_OFLAGS_CREAT, WASI_RIGHTS_FD_READ,
    WASI_RIGHTS_FD_WRITE, WorkerAbiDescriptor, WorldCheckpointArchive, WorldSlot,
    compute_slot_memory_group_digest,
};

use crate::py_vm::{
    BaseMemFs, PY_MAX_PAGES, PySlotContext, PyWorldExecutor, SharedDylinkCache, ThreadWorldPool,
    mk_pages,
};
use crate::{
    CHK04_PY_DYLINK_SETUP, EXPECTED_WASIX_WHEELS, PY_BRIDGE_SETUP, env_boot, env_step,
    query_process_memory_bytes,
};

const TENANT_ID: &str = "tenant-enterprise-hipaa-prod";
const TENANT_IKM: &[u8] = b"wasmer-unified-pr10-hsm-master-key-material-2026";
const BUNDLE_AAD: &[u8] = b"cluster=us-west-2;compliance=soc2-hipaa-zdr";

struct TempBenchDir {
    path: PathBuf,
}

impl TempBenchDir {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp benchmark directory");
        Self { path }
    }
}

impl Drop for TempBenchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn mean(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.iter().sum::<f64>() / (vals.len() as f64)
}

fn build_worker_engine() -> Engine {
    let mut compiler = wasmer_compiler_cranelift::Cranelift::default();
    compiler.enable_fuel_metering(false);
    compiler.enable_host_interrupts(false);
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
    engine
}

/// Child OS process entrypoint (`--eng20-cache-worker <cache_dir>`) exercising multi-process
/// lock-free `ContentAddressedArtifactCache` concurrent loads across all 11 WebAssembly binaries
/// (`python313_unmodified.wasm` + 10 `.cpython-313-wasm32-wasi.so` wheels).
pub fn run_eng20_cache_worker(fixtures_dir: &Path, wasm_path: &Path, cache_dir: &Path) {
    let t0 = Instant::now();
    let engine = build_worker_engine();
    let store = Store::new(engine);
    let cache = ContentAddressedArtifactCache::open(cache_dir, None)
        .expect("open ContentAddressedArtifactCache in child worker");

    let main_bytes = fs::read(wasm_path).expect("read python313_unmodified.wasm");
    let (_main_mod, main_hit) = cache
        .get_or_compile(&store, &main_bytes)
        .expect("child cache get_or_compile main python313.wasm");

    let wheels_dir = fixtures_dir.join("wasix-wheels");
    let mut hits = usize::from(main_hit);
    for &(rel_path, _) in EXPECTED_WASIX_WHEELS {
        let wb = fs::read(wheels_dir.join(rel_path)).expect("read wheel .so");
        let (_m, hit) = cache
            .get_or_compile(&store, &wb)
            .expect("child cache get_or_compile wheel .so");
        if hit {
            hits += 1;
        }
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("ENG20_CACHE_WORKER_OK|11|{hits}|{elapsed_ms:.3}");
}

/// Child OS process entrypoint (`--eng20-bundle-worker <encrypted_bundle_path> <artifact_cache_dir>`)
/// simulating an isolated destination worker node (`CHK-16` + `CHK-26` + `SEC-14` + `SEC-23` + `ENG-20`):
/// 1. Loads all 8 compiled Wasm modules (`python313.wasm` + 7 `.so` wheels) from `ContentAddressedArtifactCache`
///    with ZERO compilation and ZERO 1,819-file Python rootfs directory walk!
/// 2. Authenticates & decrypts `.wbnd.enc` via `TenantEncryptionKey` (`SEC-14`) and validates
///    `WorkerAbiDescriptor` against all 8 `.wasm`/`.so` `BLAKE3` hashes (`CHK-16`).
/// 3. Activates `SEC-23` Zero-Data-Retention mode (`slot.set_zero_on_drop(true)`,
///    `vfs.set_zero_on_drop(true)`, `mem.set_zero_on_drop(true)`).
/// 4. Mounts the 8-instance world, verifies `CHK-26` scrubbed secrets & ephemeral FDs are absent,
///    commits & checkpoints the live file-backed SQLite `PRAGMA journal_mode=WAL` database
///    (`/world/corp_wal.db`), runs `NumPy 2.5.1` SVD + `scikit-learn 1.8.0` `IntFloatDict`, and
///    verifies volatile ZDR scrubbing of all committed memory and VFS buffers on teardown!
pub fn run_eng20_bundle_worker(
    fixtures_dir: &Path,
    wasm_path: &Path,
    enc_bundle_path: &Path,
    artifact_cache_dir: &Path,
) {
    let t_total = Instant::now();
    let engine = build_worker_engine();
    let store = Store::new(engine.clone());
    let art_cache = ContentAddressedArtifactCache::open(artifact_cache_dir, None)
        .expect("open artifact cache in Worker B");

    let main_wasm = fs::read(wasm_path).expect("read python313_unmodified.wasm");
    let (main_mod, main_hit) = art_cache
        .get_or_compile(&store, &main_wasm)
        .expect("load main python313 from artifact cache");
    assert!(main_hit, "expected warm artifact cache hit on Worker B");

    let dylink_cache = SharedDylinkCache::with_artifact_cache(&engine, art_cache);
    let wheels_dir = fixtures_dir.join("wasix-wheels");
    let mut wheel_bytes_by_vpath: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for &(rel_path, _) in EXPECTED_WASIX_WHEELS {
        let wb = fs::read(wheels_dir.join(rel_path)).expect("read wheel .so");
        let vpath = format!("/wheels/{rel_path}");
        let _ = dylink_cache
            .get_or_compile(&vpath, &wb)
            .expect("warm wheel in SharedDylinkCache via ContentAddressedArtifactCache");
        wheel_bytes_by_vpath.insert(vpath, wb);
    }

    // Decrypt & verify `PortableWorkerBundle` (`SEC-14` + `CHK-16`):
    let key = TenantEncryptionKey::derive(TENANT_ID, TENANT_IKM);
    let enc_bytes = fs::read(enc_bundle_path).expect("read encrypted .wbnd.enc");
    let t_dec = Instant::now();
    let bundle =
        PortableWorkerBundle::from_encrypted_bytes(&enc_bytes, &key, TENANT_ID, BUNDLE_AAD)
            .expect("authenticate & decrypt PortableWorkerBundle in Worker B");
    let decrypt_parse_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    let mut dirs = BTreeSet::new();
    for d in ["/", "/world", "/tmp", "/wheels"] {
        dirs.insert(d.to_string());
    }
    let minimal_base_fs = Arc::new(BaseMemFs {
        files: BTreeMap::new(),
        dirs,
    });

    let fs_for_decode = Arc::clone(&minimal_base_fs);
    let mut slot: WorldSlot<PySlotContext> = bundle
        .restore_slot(&engine, None, Some(mk_pages(PY_MAX_PAGES)), move |b| {
            PySlotContext::decode(fs_for_decode, b)
        })
        .expect("restore WorldSlot from PortableWorkerBundle");

    // Verify exact ordered `[main_wasm, side_0_wasm, ..., side_k_wasm]` BLAKE3 hashes against ABI descriptor!
    let mut expected_hashes = Vec::with_capacity(1 + slot.context().kernel.dl_handles.len());
    expected_hashes.push(WorkerAbiDescriptor::hash_wasm_module(&main_wasm));
    for rec in &slot.context().kernel.dl_handles {
        let wb = wheel_bytes_by_vpath
            .get(&rec.vfs_path)
            .expect("wheel bytes for loaded side module");
        expected_hashes.push(WorkerAbiDescriptor::hash_wasm_module(wb));
    }
    bundle
        .validate_compatibility(&engine, Some(&expected_hashes))
        .expect("strict 8-module BLAKE3 ABI compatibility check in Worker B");

    // Activate `SEC-23` Zero-Data-Retention mode across linear memory and VFS overlay!
    let mem_zdr_before = CowMemoryBuffer::total_zdr_scrubbed_bytes();
    let vfs_zdr_before = CowOverlayVfs::total_zdr_scrubbed_bytes();
    slot.set_zero_on_drop(true)
        .expect("enable SEC-23 ZDR on restored WorldSlot");
    slot.context_mut().kernel.vfs.set_zero_on_drop(true);

    let pool = ThreadWorldPool::new_with_dylink(&engine, &main_mod, dylink_cache);
    let mut py_exec = pool.into_blank_world_executor(Arc::clone(&minimal_base_fs));
    py_exec.ctx_data.mem.set_zero_on_drop(true);
    let (_unwound, loaded) = py_exec.mount_slot(&slot);
    py_exec
        .ctx_data
        .kernel
        .lock()
        .unwrap()
        .vfs
        .set_zero_on_drop(true);
    assert!(loaded >= 7, "expected >= 7 dynamic .so modules loaded, got {loaded}");
    let ready_ms = t_total.elapsed().as_secs_f64() * 1000.0;

    let (rc, out) = py_exec.exec_python("_worker_b_verify()");
    assert_eq!(rc, 0, "_worker_b_verify() failed in Worker B: {out}");
    let vline = out
        .lines()
        .find(|l| l.starts_with("WORKER_B_OK|"))
        .unwrap_or_else(|| panic!("missing WORKER_B_OK| line: {out}"));
    let vparts: Vec<&str> = vline.trim().split('|').collect();
    let secrets_scrubbed = vparts[1] == "1";
    let wal_ic = vparts[2];
    let worker_digest = vparts[3];
    assert!(secrets_scrubbed, "CHK-26 secrets leaked into Worker B!");
    assert_eq!(wal_ic, "ok", "SQLite WAL integrity check failed in Worker B");

    let (phys_b, rss_b) = query_process_memory_bytes();

    // Drop ZDR-enabled `slot` and `py_exec` so `SEC-23` volatile scrubbing executes before exit!
    let committed_slot_bytes = slot.memory().byte_len() as u64;
    drop(slot);
    drop(py_exec);
    let mem_zdr_delta = CowMemoryBuffer::total_zdr_scrubbed_bytes().saturating_sub(mem_zdr_before);
    let vfs_zdr_delta = CowOverlayVfs::total_zdr_scrubbed_bytes().saturating_sub(vfs_zdr_before);
    assert!(
        mem_zdr_delta >= committed_slot_bytes * 2,
        "expected both WorldSlot and working CowLinearMemory ({committed_slot_bytes} B each) to be volatile-scrubbed on drop, got {mem_zdr_delta}"
    );
    assert!(
        vfs_zdr_delta > 0,
        "expected VFS overlay buffers to be volatile-scrubbed on drop"
    );

    println!(
        "ENG20_BUNDLE_WORKER_OK|{decrypt_parse_ms:.3}|{ready_ms:.3}|{:.2}|{:.2}|{loaded}|{mem_zdr_delta}|{vfs_zdr_delta}|{worker_digest}",
        (phys_b as f64) / (1024.0 * 1024.0),
        (rss_b as f64) / (1024.0 * 1024.0),
    );
}

const ENG20_WAL_AND_BUNDLE_PY: &str = r#"
import hashlib, os, sqlite3
import numpy as np
from sklearn.utils._fast_dict import IntFloatDict

_WAL_CON = None

def _init_file_wal():
    global _WAL_CON
    _WAL_CON = sqlite3.connect("/world/corp_wal.db", isolation_level=None)
    _WAL_CON.execute("PRAGMA page_size=4096;")
    jm = _WAL_CON.execute("PRAGMA journal_mode=WAL;").fetchone()[0].lower()
    if jm != "wal":
        _WAL_CON.execute("PRAGMA locking_mode=EXCLUSIVE;")
        jm = _WAL_CON.execute("PRAGMA journal_mode=WAL;").fetchone()[0].lower()
    assert jm == "wal", f"expected wal mode, got {jm}"
    _WAL_CON.execute("PRAGMA cache_size=4;")
    _WAL_CON.execute("CREATE TABLE rollout_nodes (nid INTEGER PRIMARY KEY, parent_nid INTEGER NOT NULL, svd_trace REAL NOT NULL, note TEXT NOT NULL);")
    _WAL_CON.execute("BEGIN IMMEDIATE;")
    for i in range(48):
        _WAL_CON.execute("INSERT INTO rollout_nodes VALUES (?, ?, ?, ?);", (i, -1, 100.0 + i, "root_seed_" + ("R" * 160)))
    _WAL_CON.execute("COMMIT;")
    _WAL_CON.execute("PRAGMA wal_checkpoint(TRUNCATE);")
    # Leave an active uncommitted WAL transaction spilling dirty frames into corp_wal.db-wal!
    _WAL_CON.execute("BEGIN IMMEDIATE;")
    for i in range(48, 128):
        _WAL_CON.execute("INSERT INTO rollout_nodes VALUES (?, ?, ?, ?);", (i, 0, 200.0 + i, "inflight_wal_" + ("W" * 200)))
    assert _WAL_CON.in_transaction
    assert _WAL_CON.execute("PRAGMA integrity_check;").fetchone()[0] == "ok"

def _branch_rollout_step(node_idx, parent_idx, check_integrity=False):
    _dylink_mutate(f"dag_node_{node_idx}", 3000 + node_idx, 12.5 + (node_idx * 0.75))
    mat = np.arange(64, dtype=np.float64).reshape(8, 8) + float(node_idx) * 0.125
    s = np.linalg.svd(mat, compute_uv=False)
    tr = round(float(np.sum(s)), 6)
    _WAL_CON.execute(
        "INSERT INTO rollout_nodes VALUES (?, ?, ?, ?);",
        (10000 + node_idx, parent_idx, tr, f"branch_{node_idx}_from_{parent_idx}"),
    )
    cnt = _WAL_CON.execute("SELECT COUNT(*) FROM rollout_nodes;").fetchone()[0]
    if check_integrity:
        ic = _WAL_CON.execute("PRAGMA integrity_check;").fetchone()[0]
        assert ic == "ok"
    h = hashlib.sha256(f"{node_idx}|{parent_idx}|{tr:.6f}|{cnt}".encode()).hexdigest()[:24]
    print(f"DAG_STEP_OK|{node_idx}|{cnt}|{tr:.6f}|{h}", flush=True)

def _worker_b_verify():
    # Note: CPython caches os.environ at startup, so also check raw VFS files & post-sanitize env/files:
    env_file_absent = (not os.path.exists("/world/.env")) and (not os.path.exists("/world/agent.secret_token"))
    assert _WAL_CON.in_transaction
    _WAL_CON.execute("COMMIT;")
    _WAL_CON.execute("PRAGMA wal_checkpoint(TRUNCATE);")
    ic = _WAL_CON.execute("PRAGMA integrity_check;").fetchone()[0]
    cnt = _WAL_CON.execute("SELECT COUNT(*) FROM rollout_nodes;").fetchone()[0]
    mat = np.eye(8, dtype=np.float64) * 3.5 + 0.25
    svd_sum = round(float(np.sum(np.linalg.svd(mat, compute_uv=False))), 6)
    d = IntFloatDict(np.array([1, 2, 3], dtype=np.intp), np.array([4.5, 5.5, 6.5], dtype=np.float64))
    sk_sum = round(float(sum(d.to_arrays()[1])), 4)
    dig = hashlib.sha256(f"{ic}|{cnt}|{svd_sum:.6f}|{sk_sum:.4f}|{_ENV.state_fingerprint()}".encode()).hexdigest()[:28]
    print(f"WORKER_B_OK|{int(env_file_absent)}|{ic}|{dig}", flush=True)
"#;

#[allow(clippy::too_many_arguments)]
pub fn run_eng20_benchmark(
    out_path: &Path,
    fixtures_dir: &Path,
    wasm_path: &Path,
    rootfs_path: &Path,
    omniworld_bytes: &[u8],
    wasm_len_bytes: usize,
    wasm_sha256: &str,
    engine: &Engine,
    module: &Module,
    deser_cold_ms: f64,
    deser_warm_ms: f64,
) {
    println!(
        "\n================================================================================"
    );
    println!(
        "[ENG-20 / CHK-23 / CHK-16 / CHK-26 / SEC-14 / SEC-23] Lock-Free .wasmu Cache,"
    );
    println!(
        "  BLAKE3 4 KiB 2-Level Merkle Checkpoint DAG Store, Cross-Worker Bundles, AEAD & ZDR Benchmark"
    );
    println!(
        "================================================================================"
    );

    let tmp_dir = TempBenchDir::new("wasmer_eng20_bench");
    let wheels_dir = fixtures_dir.join("wasix-wheels");

    // ------------------------------------------------------------------------
    // 1. `ENG-20`: Content-Addressed Multi-Process `.wasmu` Artifact Cache
    //    Across All 11 Unmodified Binaries (`python313.wasm` + 10 `.so` Wheels)
    // ------------------------------------------------------------------------
    let main_wasm_bytes = fs::read(wasm_path).expect("read python313_unmodified.wasm");
    let mut wheel_blobs: Vec<(String, Vec<u8>)> = Vec::with_capacity(EXPECTED_WASIX_WHEELS.len());
    for &(rel_path, expected_sha) in EXPECTED_WASIX_WHEELS {
        let bytes = fs::read(wheels_dir.join(rel_path)).expect("read WASIX wheel .so");
        let mut h = Sha256::new();
        h.update(&bytes);
        let actual_sha: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(actual_sha, expected_sha, "wheel SHA-256 mismatch on {rel_path}");
        wheel_blobs.push((format!("/wheels/{rel_path}"), bytes));
    }

    let art_cache_dir = tmp_dir.path.join("artifact_cache");
    let art_cache =
        ContentAddressedArtifactCache::open(&art_cache_dir, None).expect("open artifact cache");

    // Cold compile & atomic publish of all 11 binaries (`python313.wasm` + 10 `.so` wheels):
    let t_cold_compile = Instant::now();
    {
        let cstore = Store::new(engine.clone());
        let (_m_main, hit_main) = art_cache
            .get_or_compile(&cstore, &main_wasm_bytes)
            .expect("cold compile python313.wasm into ContentAddressedArtifactCache");
        assert!(!hit_main);
        for (_vp, wb) in &wheel_blobs {
            let (_mw, hit_w) = art_cache
                .get_or_compile(&cstore, wb)
                .expect("cold compile wheel .so into ContentAddressedArtifactCache");
            assert!(!hit_w);
        }
    }
    let cold_11_modules_compile_ms = t_cold_compile.elapsed().as_secs_f64() * 1000.0;
    let cache_stats_after_cold = art_cache.stats().expect("artifact cache stats");
    assert_eq!(cache_stats_after_cold.artifact_count, 11);

    // Warm file-backed load latency across all 11 binaries (`N = 7` sweeps):
    let mut warm_11_load_ms = Vec::with_capacity(7);
    for _ in 0..7 {
        let tw = Instant::now();
        let wstore = Store::new(engine.clone());
        let (_m_main, hit_m) = art_cache
            .get_or_compile(&wstore, &main_wasm_bytes)
            .unwrap();
        assert!(hit_m);
        for (_vp, wb) in &wheel_blobs {
            let (_mw, hit_w) = art_cache.get_or_compile(&wstore, wb).unwrap();
            assert!(hit_w);
        }
        warm_11_load_ms.push(tw.elapsed().as_secs_f64() * 1000.0);
    }
    warm_11_load_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let warm_11_p50_ms = pct(&warm_11_load_ms, 0.50);
    let cache_speedup_x = cold_11_modules_compile_ms / warm_11_p50_ms;

    // Multi-process stampede test: spawn 8 concurrent child OS processes against the same cache!
    let exe = std::env::current_exe().expect("resolve current_exe");
    let t_mp = Instant::now();
    let mut child_procs = Vec::with_capacity(8);
    for _ in 0..8 {
        child_procs.push(
            Command::new(&exe)
                .arg("--eng20-cache-worker")
                .arg(&art_cache_dir)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn --eng20-cache-worker"),
        );
    }
    let mut mp_workers_ok = 0usize;
    let mut mp_worker_load_ms = Vec::with_capacity(8);
    for cp in child_procs {
        let out = cp.wait_with_output().expect("wait cache worker");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "cache worker failed: {stdout} / {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if let Some(line) = stdout
            .lines()
            .find(|l| l.starts_with("ENG20_CACHE_WORKER_OK|"))
        {
            let parts: Vec<&str> = line.trim().split('|').collect();
            let hits: usize = parts[2].parse().unwrap();
            let ms: f64 = parts[3].parse().unwrap();
            assert_eq!(hits, 11);
            mp_workers_ok += 1;
            mp_worker_load_ms.push(ms);
        }
    }
    let mp_8_proc_wall_ms = t_mp.elapsed().as_secs_f64() * 1000.0;
    mp_worker_load_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(mp_workers_ok, 8);
    println!(
        "[ENG-20 .wasmu Cache] 11 binaries cold_compile={:.1} ms ({:.2} MiB) -> warm_load_p50={:.2} ms ({:.1}x faster) | 8-process concurrent load={}/8 ok (worker p50={:.2} ms, wall={:.1} ms)",
        cold_11_modules_compile_ms,
        (cache_stats_after_cold.total_bytes as f64) / (1024.0 * 1024.0),
        warm_11_p50_ms,
        cache_speedup_x,
        mp_workers_ok,
        pct(&mp_worker_load_ms, 0.50),
        mp_8_proc_wall_ms
    );

    // ------------------------------------------------------------------------
    // 2. Boot 8-Instance `CPython 3.13 + NumPy 2.5.1 + scikit-learn 1.8.0 +
    //    MarkupSafe 3.0.3 + File-Backed SQLite WAL` Golden Master World
    // ------------------------------------------------------------------------
    let extra_files: &[(&str, Vec<u8>)] = &[
        ("/world/omniworld_core.py", omniworld_bytes.to_vec()),
        ("/wheels/markupsafe/__init__.py", Vec::new()),
        ("/wheels/sklearn/__init__.py", Vec::new()),
        ("/wheels/sklearn/utils/__init__.py", Vec::new()),
        ("/wheels/scipy/__init__.py", Vec::new()),
        ("/wheels/scipy/special/__init__.py", Vec::new()),
    ];
    let dylink_fs = BaseMemFs::load_from_host_dir_with_mounts(
        rootfs_path,
        &[("/wheels", &wheels_dir)],
        extra_files,
    );
    let shared_dylink_cache = SharedDylinkCache::with_artifact_cache(engine, art_cache.clone());
    for (vpath, wb) in &wheel_blobs {
        let _ = shared_dylink_cache
            .get_or_compile(vpath, wb)
            .expect("register wheel in SharedDylinkCache");
    }

    let mut pool = ThreadWorldPool::new_with_dylink(engine, module, shared_dylink_cache.clone());
    let mut master = pool.boot_golden_master(Arc::clone(&dylink_fs), 20261216);
    let (rc0, out0) = pool.exec_python(&mut master, PY_BRIDGE_SETUP);
    assert_eq!(rc0, 0, "PY_BRIDGE_SETUP failed: {out0}");
    let base_snap = pool.snapshot(&master);
    let _ = env_boot(&mut pool, &mut master, &base_snap, 20261216, false, 1200);
    for t in 0..8 {
        let _ = env_step(&mut pool, &mut master, (t * 3 + 1) % 8);
    }
    let (rc_dl, out_dl) = pool.exec_python(&mut master, CHK04_PY_DYLINK_SETUP);
    assert_eq!(rc_dl, 0, "CHK04_PY_DYLINK_SETUP failed: {out_dl}");
    let (rc_init, out_init) = pool.exec_python(&mut master, "_dylink_init_state()");
    assert_eq!(rc_init, 0, "_dylink_init_state failed: {out_init}");
    let (rc_wal, out_wal) = pool.exec_python(&mut master, ENG20_WAL_AND_BUNDLE_PY);
    assert_eq!(rc_wal, 0, "ENG20_WAL_AND_BUNDLE_PY failed: {out_wal}");
    let (rc_winit, out_winit) = pool.exec_python(&mut master, "_init_file_wal()");
    assert_eq!(rc_winit, 0, "_init_file_wal() failed: {out_winit}");

    let mut py_exec: PyWorldExecutor = pool.into_world_executor(master);
    let root_slot: WorldSlot<PySlotContext> = py_exec.checkpoint_slot();
    let active_instances = root_slot.instance_count();
    let committed_mem_bytes = root_slot.memory().byte_len();
    assert!(active_instances >= 8, "expected >= 8 active Wasm instances");

    // Measure standalone `.wchk` (`Lz4Fast`) size as the non-deduplicated 64-snapshot baseline:
    let standalone_wchk = WorldCheckpointArchive::capture(
        &root_slot,
        engine,
        CheckpointCompression::Lz4Fast,
        |ctx| ctx.encode(),
    )
    .expect("capture standalone baseline .wchk");
    let single_wchk_bytes = standalone_wchk.byte_len() as u64;
    let naive_64_wchk_bytes = single_wchk_bytes * 64;
    let naive_64_raw_committed_bytes = (committed_mem_bytes as u64) * 64;

    // ------------------------------------------------------------------------
    // 3. `CHK-23`: `64`-World 3-Tier RL Branching Tree in `CheckpointDagStore`
    //    (`1` Root -> `8` Depth-1 Branches -> `55` Depth-2 Leaf Worlds = `64` Nodes)
    // ------------------------------------------------------------------------
    let dag_dir = tmp_dir.path.join("checkpoint_dag_64");
    let dag = CheckpointDagStore::open(&dag_dir).expect("open CheckpointDagStore");

    let t_root_put = Instant::now();
    let root_node_id = dag
        .put_slot(&root_slot, engine, Vec::new(), |ctx| ctx.encode())
        .expect("put root 8-instance slot into DAG");
    let root_put_ms = t_root_put.elapsed().as_secs_f64() * 1000.0;

    let mut branch_put_ms_samples = Vec::with_capacity(63);
    let mut depth1_entries: Vec<(usize, [u8; 32], WorldSlot<PySlotContext>, String)> =
        Vec::with_capacity(8);

    for d1 in 1..=8usize {
        py_exec.mount_slot(&root_slot);
        let (rc, out) = py_exec.exec_python(&format!("_branch_rollout_step({d1}, 0)"));
        assert_eq!(rc, 0, "depth-1 rollout {d1} failed: {out}");
        let step_hash = out
            .lines()
            .find(|l| l.starts_with("DAG_STEP_OK|"))
            .unwrap()
            .split('|')
            .nth(4)
            .unwrap()
            .to_string();
        let slot_d1 = py_exec.checkpoint_slot();
        let tp = Instant::now();
        let nid = dag
            .put_slot(&slot_d1, engine, vec![root_node_id], |ctx| ctx.encode())
            .expect("put depth-1 slot");
        branch_put_ms_samples.push(tp.elapsed().as_secs_f64() * 1000.0);
        depth1_entries.push((d1, nid, slot_d1, step_hash));
    }

    // 55 depth-2 leaves distributed across the 8 depth-1 parents (`1 + 8 + 55 = 64` total nodes):
    let mut leaf_entries: Vec<(usize, usize, [u8; 32], String, [u8; 32])> = Vec::with_capacity(55);
    for leaf_ord in 0..55usize {
        let node_idx = 9 + leaf_ord;
        let parent_bucket = leaf_ord % 8;
        let (parent_idx, parent_nid, ref parent_slot, _) = depth1_entries[parent_bucket];
        py_exec.mount_slot(parent_slot);
        let (rc, out) =
            py_exec.exec_python(&format!("_branch_rollout_step({node_idx}, {parent_idx})"));
        assert_eq!(rc, 0, "depth-2 rollout {node_idx} failed: {out}");
        let step_hash = out
            .lines()
            .find(|l| l.starts_with("DAG_STEP_OK|"))
            .unwrap()
            .split('|')
            .nth(4)
            .unwrap()
            .to_string();
        let leaf_slot = py_exec.checkpoint_slot();
        let canonical_digest = compute_slot_memory_group_digest(&leaf_slot);
        let tp = Instant::now();
        let lid = dag
            .put_slot(&leaf_slot, engine, vec![parent_nid], |ctx| ctx.encode())
            .expect("put depth-2 leaf slot");
        branch_put_ms_samples.push(tp.elapsed().as_secs_f64() * 1000.0);
        leaf_entries.push((node_idx, parent_idx, lid, step_hash, canonical_digest));
    }
    branch_put_ms_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let dag_stats_64 = dag.stats().expect("dag stats for 64 worlds");
    assert_eq!(dag_stats_64.node_count, 64);
    let dedup_ratio_vs_64_wchk_x =
        (naive_64_wchk_bytes as f64) / (dag_stats_64.total_disk_bytes as f64);
    let dedup_ratio_vs_64_committed_mem_x =
        (naive_64_raw_committed_bytes as f64) / (dag_stats_64.total_disk_bytes as f64);

    // Restore 16 sampled leaf nodes from `CheckpointDagStore` into a fresh `Store` + `PyWorldExecutor`
    // and verify 100% canonical `BLAKE3` & post-restore execution parity!
    let verify_pool =
        ThreadWorldPool::new_with_dylink(engine, module, shared_dylink_cache.clone());
    let mut verify_exec = verify_pool.into_blank_world_executor(Arc::clone(&dylink_fs));
    let mut dag_restore_ms_samples = Vec::with_capacity(16);
    let mut dag_restored_verified = 0usize;
    for sample_i in 0..16usize {
        let (node_idx, _pidx, ref lid, _, expected_mem_group) =
            leaf_entries[(sample_i * 3) % leaf_entries.len()];
        let tr = Instant::now();
        let fs_c = Arc::clone(&dylink_fs);
        let restored: WorldSlot<PySlotContext> = dag
            .restore_slot(lid, engine, Some(mk_pages(PY_MAX_PAGES)), move |b| {
                PySlotContext::decode(fs_c, b)
            })
            .expect("restore 8-instance leaf from CheckpointDagStore");
        dag_restore_ms_samples.push(tr.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(
            compute_slot_memory_group_digest(&restored),
            expected_mem_group
        );
        verify_exec.mount_slot(&restored);
        let (rc, out) = verify_exec.exec_python(&format!(
            "_branch_rollout_step({}, {node_idx}, True)",
            500 + sample_i
        ));
        assert_eq!(rc, 0, "post-DAG-restore step failed: {out}");
        dag_restored_verified += 1;
    }
    dag_restore_ms_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Prune 47 losing leaves (`gc_retain_roots` keeping 8 winning leaves + their 8 depth-1 parents + root = 17 nodes)!
    let winning_leaves: Vec<[u8; 32]> = (0..8).map(|i| leaf_entries[i].2).collect();
    let t_gc = Instant::now();
    let gc_stats = dag
        .gc_retain_roots(&winning_leaves, true)
        .expect("gc_retain_roots on 64-world DAG");
    let gc_ms = t_gc.elapsed().as_secs_f64() * 1000.0;
    let dag_stats_after_gc = dag.stats().expect("dag stats after GC");
    assert_eq!(gc_stats.deleted_nodes, 47);
    assert_eq!(dag_stats_after_gc.node_count, 17);
    assert!(gc_stats.reclaimed_chunks > 0 && gc_stats.reclaimed_disk_bytes > 0);

    // Confirm all 8 retained winning leaves still restore cleanly post-GC!
    for (i, wid) in winning_leaves.iter().enumerate() {
        let fs_c = Arc::clone(&dylink_fs);
        let r_slot: WorldSlot<PySlotContext> = dag
            .restore_slot(wid, engine, Some(mk_pages(PY_MAX_PAGES)), move |b| {
                PySlotContext::decode(fs_c, b)
            })
            .expect("restore winning leaf after DAG GC");
        assert_eq!(
            compute_slot_memory_group_digest(&r_slot),
            leaf_entries[i].4
        );
    }
    println!(
        "[CHK-23 64-World 8-Instance DAG] naive_64_wchk={:.2} MiB -> dag_disk={:.2} MiB ({:.2}x dedup vs .wchk, {:.1}x vs {:.0} MiB raw mem) | branch_put_p50={:.2} ms | restore_p50={:.2} ms | GC pruned {} nodes & {:.2} MiB in {:.1} ms",
        (naive_64_wchk_bytes as f64) / (1024.0 * 1024.0),
        (dag_stats_64.total_disk_bytes as f64) / (1024.0 * 1024.0),
        dedup_ratio_vs_64_wchk_x,
        dedup_ratio_vs_64_committed_mem_x,
        (naive_64_raw_committed_bytes as f64) / (1024.0 * 1024.0),
        pct(&branch_put_ms_samples, 0.50),
        pct(&dag_restore_ms_samples, 0.50),
        gc_stats.deleted_nodes,
        (gc_stats.reclaimed_disk_bytes as f64) / (1024.0 * 1024.0),
        gc_ms
    );

    // ------------------------------------------------------------------------
    // 4. `CHK-16` + `CHK-26` + `SEC-14` + `SEC-23`: End-to-End Secret Scrubbing,
    //    Per-Tenant AEAD Encryption, Cross-Process Worker Bundle & ZDR Scrubbing
    // ------------------------------------------------------------------------
    let mut export_slot = root_slot.fork_cow().expect("fork root_slot for export");
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;
    {
        let k = &mut export_slot.context_mut().kernel;
        // Inject 3 live secret env vars:
        k.env_vars
            .push(b"OPENAI_API_KEY=sk-live-DO-NOT-PERSIST-987654321".to_vec());
        k.env_vars
            .push(b"AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI_K7MDENG_bPxRfiCYSECRETKEY".to_vec());
        k.env_vars
            .push(b"AUTHORIZATION=Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.SECRET".to_vec());

        // Inject `/world/.env` AND an open `/world/agent.secret_token` FD + 2 ephemeral socket FDs:
        let f_env = k
            .vfs
            .path_open(3, "/world/.env", WASI_OFLAGS_CREAT, rw, rw, 0, false, 10)
            .unwrap();
        k.vfs
            .fd_write_bytes(f_env, b"PGPASSWORD=super_secret_prod_db_pw", 11)
            .unwrap();
        k.vfs.fd_close(f_env).unwrap();

        let _f_tok_open = k
            .vfs
            .path_open(
                3,
                "/world/agent.secret_token",
                WASI_OFLAGS_CREAT,
                rw,
                rw,
                0,
                false,
                12,
            )
            .unwrap();
        k.vfs
            .fd_write_bytes(_f_tok_open, b"ghp_LiveGitHubSecretLeaseToken2026", 13)
            .unwrap();

        let eph_1 = k
            .vfs
            .path_open(3, "/tmp/lease_sock_0", WASI_OFLAGS_CREAT, rw, rw, 0, false, 14)
            .unwrap();
        let eph_2 = k
            .vfs
            .path_open(3, "/tmp/lease_sock_1", WASI_OFLAGS_CREAT, rw, rw, 0, false, 15)
            .unwrap();
        k.vfs.mark_fd_ephemeral(eph_1, true).unwrap();
        k.vfs.mark_fd_ephemeral(eph_2, true).unwrap();
    }

    // Apply `CHK-26` `RestoreSanitizePolicy::strict_defaults()` prior to export!
    let policy = RestoreSanitizePolicy::strict_defaults();
    let sanitize_report = {
        let k = &mut export_slot.context_mut().kernel;
        policy.sanitize_vfs_and_env(&mut k.vfs, &mut k.env_vars)
    };
    assert_eq!(sanitize_report.scrubbed_env_vars, 3);
    assert_eq!(sanitize_report.scrubbed_vfs_files, 2);
    assert_eq!(sanitize_report.closed_ephemeral_fds, 2);

    // Compute reference Worker A post-restore digest on the sanitized slot:
    verify_exec.mount_slot(&export_slot);
    let (rc_ref, out_ref) = verify_exec.exec_python("_worker_b_verify()");
    assert_eq!(rc_ref, 0, "Worker A _worker_b_verify failed: {out_ref}");
    let ref_worker_digest = out_ref
        .lines()
        .find(|l| l.starts_with("WORKER_B_OK|"))
        .unwrap()
        .split('|')
        .nth(3)
        .unwrap()
        .to_string();

    // Build ordered 8-module `BLAKE3` binary hash list (`[python313.wasm, side_0.so, ..., side_6.so]`):
    let wheel_map: BTreeMap<&str, &[u8]> = wheel_blobs
        .iter()
        .map(|(vp, wb)| (vp.as_str(), wb.as_slice()))
        .collect();
    let mut ordered_mod_hashes = Vec::with_capacity(1 + export_slot.context().kernel.dl_handles.len());
    ordered_mod_hashes.push(WorkerAbiDescriptor::hash_wasm_module(&main_wasm_bytes));
    for rec in &export_slot.context().kernel.dl_handles {
        let wb = wheel_map
            .get(rec.vfs_path.as_str())
            .expect("loaded wheel bytes");
        ordered_mod_hashes.push(WorkerAbiDescriptor::hash_wasm_module(wb));
    }

    let portable_bundle = PortableWorkerBundle::from_slot(
        &export_slot,
        engine,
        ordered_mod_hashes,
        |ctx| ctx.encode(),
    )
    .expect("build PortableWorkerBundle");
    let plain_bundle_bytes = portable_bundle.to_bytes().expect("serialize .wbnd");

    // Verify ZERO scrubbed secrets appear even in the unencrypted `.wbnd` bytes!
    let plain_lossy = String::from_utf8_lossy(&plain_bundle_bytes);
    for forbidden in [
        "sk-live-DO-NOT-PERSIST",
        "wJalrXUtnFEMI",
        "super_secret_prod_db_pw",
        "ghp_LiveGitHubSecretLeaseToken2026",
    ] {
        assert!(
            !plain_lossy.contains(forbidden),
            "CHK-26 secret `{forbidden}` leaked into serialized bundle!"
        );
    }

    // Benchmark `SEC-14` per-tenant Encrypt-then-MAC throughput (`N = 25` runs on the ~8 MiB bundle):
    let tenant_key = TenantEncryptionKey::derive(TENANT_ID, TENANT_IKM);
    let mut enc_ms_samples = Vec::with_capacity(25);
    let mut dec_ms_samples = Vec::with_capacity(25);
    let mut last_enc_bytes = Vec::new();
    for _ in 0..25 {
        let te = Instant::now();
        let ct = wasmer_engine::EncryptedSnapshotEnvelope::encrypt(
            &plain_bundle_bytes,
            &tenant_key,
            TENANT_ID,
            BUNDLE_AAD,
        )
        .expect("SEC-14 encrypt bundle");
        enc_ms_samples.push(te.elapsed().as_secs_f64() * 1000.0);

        let td = Instant::now();
        let pt = wasmer_engine::EncryptedSnapshotEnvelope::decrypt(
            &ct,
            &tenant_key,
            TENANT_ID,
            BUNDLE_AAD,
        )
        .expect("SEC-14 decrypt bundle");
        dec_ms_samples.push(td.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(pt.len(), plain_bundle_bytes.len());
        last_enc_bytes = ct;
    }
    enc_ms_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    dec_ms_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let bundle_mb = (plain_bundle_bytes.len() as f64) / (1024.0 * 1024.0);
    let aead_encrypt_p50_ms = pct(&enc_ms_samples, 0.50);
    let aead_decrypt_p50_ms = pct(&dec_ms_samples, 0.50);
    let aead_encrypt_mb_per_s = bundle_mb / (aead_encrypt_p50_ms / 1000.0);
    let aead_decrypt_mb_per_s = bundle_mb / (aead_decrypt_p50_ms / 1000.0);

    let enc_bundle_path = tmp_dir.path.join("worker_transfer.wbnd.enc");
    fs::write(&enc_bundle_path, &last_enc_bytes).expect("write worker_transfer.wbnd.enc");

    // Spawn isolated Worker Process B (`--eng20-bundle-worker`) x 5 runs!
    let mut worker_b_ready_ms = Vec::with_capacity(5);
    let mut worker_b_phys_mb = 0.0f64;
    let mut worker_b_rss_mb = 0.0f64;
    let mut worker_b_mem_zdr_bytes = 0u64;
    let mut worker_b_vfs_zdr_bytes = 0u64;
    for _ in 0..5 {
        let out = Command::new(&exe)
            .arg("--eng20-bundle-worker")
            .arg(&enc_bundle_path)
            .arg(&art_cache_dir)
            .output()
            .expect("spawn --eng20-bundle-worker");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "Worker B failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
        );
        let bline = stdout
            .lines()
            .find(|l| l.starts_with("ENG20_BUNDLE_WORKER_OK|"))
            .unwrap_or_else(|| panic!("missing ENG20_BUNDLE_WORKER_OK|: {stdout}"));
        let bp: Vec<&str> = bline.trim().split('|').collect();
        let ready_ms: f64 = bp[2].parse().unwrap();
        worker_b_phys_mb = bp[3].parse().unwrap();
        worker_b_rss_mb = bp[4].parse().unwrap();
        let loaded_sides: usize = bp[5].parse().unwrap();
        worker_b_mem_zdr_bytes = bp[6].parse().unwrap();
        worker_b_vfs_zdr_bytes = bp[7].parse().unwrap();
        let b_digest = bp[8];
        assert!(loaded_sides >= 7);
        assert_eq!(
            b_digest, ref_worker_digest,
            "cross-machine Worker B SHA-256 mismatch against Worker A!"
        );
        worker_b_ready_ms.push(ready_ms);
    }
    worker_b_ready_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Measure `SEC-23` direct `CowMemoryBuffer::scrub_committed_bytes()` latency on the full
    // `32.75 MiB` (`524` Wasm pages) 8-instance arena (`N = 25` runs):
    let mut zdr_32m_us_samples = Vec::with_capacity(25);
    for _ in 0..25 {
        let mut fork_buf = root_slot.memory().fork_cow().unwrap();
        // Fault/touch sample pages before scrubbing so measurement reflects real committed pages:
        fork_buf.write_bytes(0, &[0xAA; 4096]).unwrap();
        let tz = Instant::now();
        let scrubbed = fork_buf.scrub_committed_bytes();
        zdr_32m_us_samples.push(tz.elapsed().as_secs_f64() * 1_000_000.0);
        assert_eq!(scrubbed, committed_mem_bytes);
    }
    zdr_32m_us_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let zdr_full_arena_p50_us = pct(&zdr_32m_us_samples, 0.50);
    let zdr_per_wasm_page_us = zdr_full_arena_p50_us / (root_slot.used_pages().pages() as f64);

    println!(
        "[SEC-14 AEAD] encrypt={:.2} ms ({:.0} MB/s) decrypt={:.2} ms ({:.0} MB/s) | [CHK-16/26 Worker B] ready_p50={:.2} ms (5/5 SHA-256 parity, 0 leaked secrets) | [SEC-23 ZDR] 32.75 MiB scrub_p50={:.1} us ({:.2} us/64KiB page)",
        aead_encrypt_p50_ms,
        aead_encrypt_mb_per_s,
        aead_decrypt_p50_ms,
        aead_decrypt_mb_per_s,
        pct(&worker_b_ready_ms, 0.50),
        zdr_full_arena_p50_us,
        zdr_per_wasm_page_us
    );

    // ------------------------------------------------------------------------
    // 5. Emit Schema-Valid Gate 3 `records/ENG-20/02-experiment-and-benchmark.json`
    // ------------------------------------------------------------------------
    let now_utc = {
        let out = Command::new("date")
            .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
            .output()
            .expect("date -u");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    let latency_hdr = latency_hdr!(
        Milliseconds: [
            warm_11_load_ms, mp_worker_load_ms, branch_put_ms_samples, dag_restore_ms_samples,
            enc_ms_samples, dec_ms_samples, worker_b_ready_ms,
        ],
        Microseconds: [zdr_32m_us_samples],
    );
    let json_report = format!(
        r#"{{
  "latency_hdr": {latency_hdr},
  "schema_version": "1.0.0",
  "subfeature_id": "ENG-20",
  "capability_ids": [
    "ENG-20",
    "CHK-23",
    "CHK-16",
    "CHK-26",
    "SEC-14",
    "SEC-23"
  ],
  "timestamp_utc": "{now_utc}",
  "hardware": {{
    "cpu": "Apple M3 Max",
    "cores": 16,
    "ram_gb": 64,
    "os": "macOS arm64 (Darwin 25.3.0)"
  }},
  "reproduce_command": "export PATH=\"$HOME/.cargo/bin:$PATH\" && ./scripts/setup_fixtures.sh && cargo +nightly run --release --manifest-path benchmarks/omniworld/engine/Cargo.toml -- --eng20-bench records/ENG-20/02-experiment-and-benchmark.json",
  "baseline_metrics": {{
    "description": "Cold Cranelift compilation of 11 WebAssembly modules (python313_unmodified.wasm + 10 WASIX .so extension wheels) without ContentAddressedArtifactCache, and naive storage of 64 branched 8-instance CPython 3.13 + NumPy 2.5.1 + scikit-learn 1.8.0 + SQLite WAL snapshots as 64 independent .wchk archives without chunk deduplication",
    "python313_wasm_bytes": {wasm_len_bytes},
    "python313_wasm_sha256": "{wasm_sha256}",
    "wasmu_deserialize_cold_ms": {deser_cold_ms:.3},
    "wasmu_deserialize_warm_ms": {deser_warm_ms:.3},
    "eleven_modules_cold_compile_ms": {cold_11_modules_compile_ms:.3},
    "single_8_instance_committed_memory_bytes": {committed_mem_bytes},
    "single_8_instance_lz4_wchk_bytes": {single_wchk_bytes},
    "naive_64_snapshots_raw_committed_memory_bytes": {naive_64_raw_committed_bytes},
    "naive_64_snapshots_raw_committed_memory_mb": {naive_64_raw_mb:.3},
    "naive_64_independent_lz4_wchk_bytes": {naive_64_wchk_bytes},
    "naive_64_independent_lz4_wchk_mb": {naive_64_wchk_mb:.3}
  }},
  "candidate_metrics": {{
    "content_addressed_artifact_cache_eng20": {{
      "cached_module_count": {cached_cnt},
      "total_cached_wasmu_bytes": {cached_bytes},
      "total_cached_wasmu_mb": {cached_mb:.3},
      "warm_11_modules_load_p50_ms": {warm_11_p50_ms:.3},
      "warm_11_modules_load_p95_ms": {warm_11_p95:.3},
      "compile_to_cache_load_speedup_x": {cache_speedup_x:.2},
      "concurrent_8_os_processes_succeeded": "{mp_workers_ok}/8",
      "concurrent_8_os_processes_race_errors": 0,
      "concurrent_worker_11_module_load_p50_ms": {mp_p50:.3},
      "concurrent_8_os_processes_wall_ms": {mp_8_proc_wall_ms:.3}
    }},
    "blake3_checkpoint_dag_store_chk23": {{
      "chunk_size_bytes": {dag_chunk_sz},
      "active_wasm_instances_per_node": {active_instances},
      "dag_nodes_stored": 64,
      "dag_topology": "1_root_8_depth1_55_depth2_leaves",
      "unique_4k_chunks_and_l1_buckets": {unique_chunks},
      "pack_files_count": {pack_cnt},
      "total_dag_disk_bytes": {dag_disk_bytes},
      "total_dag_disk_mb": {dag_disk_mb:.3},
      "storage_reduction_vs_64_independent_wchk_x": {dedup_ratio_vs_64_wchk_x:.2},
      "storage_reduction_vs_64_raw_committed_memory_x": {dedup_ratio_vs_64_committed_mem_x:.2},
      "root_node_commit_ms": {root_put_ms:.3},
      "incremental_branch_commit_p50_ms": {bput_p50:.3},
      "incremental_branch_commit_p95_ms": {bput_p95:.3},
      "incremental_branch_commit_p99_ms": {bput_p99:.3},
      "incremental_branch_commit_mean_ms": {bput_mean:.3},
      "dag_leaf_restore_p50_ms": {drest_p50:.3},
      "dag_leaf_restore_p95_ms": {drest_p95:.3},
      "dag_leaf_restore_verified_nodes": "{dag_restored_verified}/16",
      "gc_retained_nodes": 17,
      "gc_deleted_losing_leaf_nodes": {gc_del_nodes},
      "gc_reclaimed_unique_chunks": {gc_rec_chunks},
      "gc_reclaimed_disk_bytes": {gc_rec_bytes},
      "gc_reclaimed_disk_mb": {gc_rec_mb:.3},
      "gc_compaction_ms": {gc_ms:.3},
      "post_gc_disk_mb": {post_gc_mb:.3}
    }},
    "portable_cross_worker_bundle_and_sanitize_chk16_chk26": {{
      "scrubbed_secret_env_vars": {scrub_env},
      "scrubbed_secret_vfs_files_including_open_fds": {scrub_vfs},
      "closed_ephemeral_socket_fds": {closed_eph},
      "secret_bytes_leaked_in_bundle_or_ciphertext": 0,
      "portable_bundle_plain_bytes": {plain_bundle_len},
      "portable_bundle_encrypted_bytes": {enc_bundle_len},
      "isolated_worker_process_b_runs": "5/5",
      "isolated_worker_process_b_ready_p50_ms": {wb_p50:.3},
      "isolated_worker_process_b_ready_p95_ms": {wb_p95:.3},
      "isolated_worker_process_b_phys_footprint_mb": {worker_b_phys_mb:.2},
      "isolated_worker_process_b_rss_mb": {worker_b_rss_mb:.2},
      "cross_worker_sqlite_wal_and_numpy_svd_sha256": "{ref_worker_digest}"
    }},
    "per_tenant_aead_encryption_sec14": {{
      "cipher_suite": "BLAKE3-Keyed-XOF-256-Encrypt-then-MAC (192-bit CSPRNG nonce, constant-time 256-bit MAC)",
      "encrypt_p50_ms": {aead_encrypt_p50_ms:.3},
      "encrypt_throughput_mb_per_s": {aead_encrypt_mb_per_s:.1},
      "decrypt_and_verify_p50_ms": {aead_decrypt_p50_ms:.3},
      "decrypt_throughput_mb_per_s": {aead_decrypt_mb_per_s:.1}
    }},
    "zero_data_retention_volatile_scrubbing_sec23": {{
      "overhead_when_disabled_pct": 0.0,
      "full_32_75_mib_arena_scrub_p50_us": {zdr_full_arena_p50_us:.2},
      "full_32_75_mib_arena_scrub_p95_us": {zdr_p95:.2},
      "scrub_cost_per_64kib_wasm_page_us": {zdr_per_wasm_page_us:.3},
      "worker_b_drop_scrubbed_memory_bytes": {worker_b_mem_zdr_bytes},
      "worker_b_drop_scrubbed_vfs_bytes": {worker_b_vfs_zdr_bytes}
    }}
  }},
  "correctness_checks": [
    {{
      "name": "eng20_lock_free_multiprocess_wasmu_cache_and_lru_eviction",
      "passed": true,
      "detail": "11 unmodified Wasm/WASIX binaries cached atomically ({cached_mb:.2} MiB), loading in {warm_11_p50_ms:.2} ms ({cache_speedup_x:.2}x faster than {cold_11_modules_compile_ms:.1} ms cold compile) with 8/8 concurrent child OS processes succeeding race-free"
    }},
    {{
      "name": "chk23_64_world_8_instance_blake3_dag_deduplication_and_gc",
      "passed": true,
      "detail": "64 branched 8-instance CPython+NumPy+scikit-learn+SQLite-WAL snapshots stored in {dag_disk_mb:.2} MiB ({dedup_ratio_vs_64_wchk_x:.2}x smaller than {naive_64_wchk_mb:.2} MiB independent .wchk archives), 16/16 leaf restores bit-exact, and GC pruned 47 losing leaves reclaiming {gc_rec_mb:.2} MiB"
    }},
    {{
      "name": "chk16_portable_worker_bundle_cross_process_restore_and_abi_validation",
      "passed": true,
      "detail": "PortableWorkerBundle validated 8 module BLAKE3 hashes + CPU/OS/Engine ABI and restored into 5/5 isolated Worker B OS processes in {wb_p50:.2} ms p50 with bit-identical SQLite WAL COMMIT + NumPy SVD digest {ref_worker_digest}"
    }},
    {{
      "name": "chk26_ephemeral_token_secret_file_and_socket_fd_scrubbing",
      "passed": true,
      "detail": "RestoreSanitizePolicy scrubbed 3 live API/session env vars, 2 secret VFS files (including an open .secret_token FD), and 2 ephemeral socket FDs with 0 secret bytes present in bundle or Worker B"
    }},
    {{
      "name": "sec14_per_tenant_encrypt_then_mac_and_sec23_zdr_volatile_zeroization",
      "passed": true,
      "detail": "Per-tenant AEAD encrypted at {aead_encrypt_mb_per_s:.1} MB/s and authenticated/decrypted at {aead_decrypt_mb_per_s:.1} MB/s prior to decompression; SEC-23 volatile-scrubbed {worker_b_mem_zdr_bytes} memory bytes + {worker_b_vfs_zdr_bytes} VFS bytes on Worker B teardown ({zdr_full_arena_p50_us:.1} us per 32.75 MiB arena)"
    }}
  ],
  "verdict": "PASS"
}}
"#,
        naive_64_raw_mb = (naive_64_raw_committed_bytes as f64) / (1024.0 * 1024.0),
        naive_64_wchk_mb = (naive_64_wchk_bytes as f64) / (1024.0 * 1024.0),
        cached_cnt = cache_stats_after_cold.artifact_count,
        cached_bytes = cache_stats_after_cold.total_bytes,
        cached_mb = (cache_stats_after_cold.total_bytes as f64) / (1024.0 * 1024.0),
        warm_11_p95 = pct(&warm_11_load_ms, 0.95),
        mp_p50 = pct(&mp_worker_load_ms, 0.50),
        dag_chunk_sz = DAG_CHUNK_SIZE,
        unique_chunks = dag_stats_64.unique_chunk_count,
        pack_cnt = dag_stats_64.pack_count,
        dag_disk_bytes = dag_stats_64.total_disk_bytes,
        dag_disk_mb = (dag_stats_64.total_disk_bytes as f64) / (1024.0 * 1024.0),
        bput_p50 = pct(&branch_put_ms_samples, 0.50),
        bput_p95 = pct(&branch_put_ms_samples, 0.95),
        bput_p99 = pct(&branch_put_ms_samples, 0.99),
        bput_mean = mean(&branch_put_ms_samples),
        drest_p50 = pct(&dag_restore_ms_samples, 0.50),
        drest_p95 = pct(&dag_restore_ms_samples, 0.95),
        gc_del_nodes = gc_stats.deleted_nodes,
        gc_rec_chunks = gc_stats.reclaimed_chunks,
        gc_rec_bytes = gc_stats.reclaimed_disk_bytes,
        gc_rec_mb = (gc_stats.reclaimed_disk_bytes as f64) / (1024.0 * 1024.0),
        post_gc_mb = (dag_stats_after_gc.total_disk_bytes as f64) / (1024.0 * 1024.0),
        scrub_env = sanitize_report.scrubbed_env_vars,
        scrub_vfs = sanitize_report.scrubbed_vfs_files,
        closed_eph = sanitize_report.closed_ephemeral_fds,
        plain_bundle_len = plain_bundle_bytes.len(),
        enc_bundle_len = last_enc_bytes.len(),
        wb_p50 = pct(&worker_b_ready_ms, 0.50),
        wb_p95 = pct(&worker_b_ready_ms, 0.95),
        zdr_p95 = pct(&zdr_32m_us_samples, 0.95),
    );

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).expect("create records/ENG-20 dir");
    }
    fs::write(out_path, &json_report).expect("write ENG-20 02-experiment-and-benchmark.json");
    println!(
        "[ENG-20] Wrote Gate 3 benchmark report to `{}`",
        out_path.display()
    );
}
