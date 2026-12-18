//! AGT-21: scale-to-zero hibernation of real CPython 3.13 WASIX worlds.
//!
//! Each world holds a live Python heap (30,000 dict entries), a SQLite
//! database with 2,000 rows plus an uncommitted transaction, and an open log
//! file. Worlds are hibernated to `.whib` images, dropped from memory, and woken
//! by mapping their memory file on demand.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use sha2::{Digest, Sha256};
use wasmer_engine::{
    CheckpointCompression, Engine, HibernateOptions, HibernationBaseImage, HibernationReceipt,
    Module, WakeOptions, WakeVerification, WorldCheckpointArchive, WorldSlot,
};

use crate::py_vm::{
    BaseMemFs, PY_MAX_PAGES, PySlotContext, PyWorldExecutor, ThreadWorldPool,
    build_engine_and_module, mk_pages,
};
use crate::query_process_memory_bytes;

/// Guest and native baselines share this workload.
pub const WORKLOAD: &str = include_str!("../../agt21_workload.py");

const ROOT: &str = "/tmp";
const WORLDS: usize = 16;
const WAKE_ROUNDS: usize = 12;
const COLD_SAMPLES: usize = 128;
const STEADY_REQUESTS: usize = 20;

fn fixtures_dir() -> PathBuf {
    std::env::var_os("UNIFIED_OMNI_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures"))
}

fn image_dir() -> PathBuf {
    let dir = std::env::var_os("AGT21_IMAGE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".local/share/unified-ci/agt-21-2026-12-17/images")
        });
    fs::create_dir_all(&dir).expect("image directory");
    dir
}

fn engine_and_module() -> (Engine, Module) {
    let dir = fixtures_dir();
    let wasm = dir.join("python313_unmodified.wasm");
    crate::verify_unmodified_python_wasm(&wasm);
    let (engine, module, _, _) =
        build_engine_and_module(&wasm, &dir.join("python313_unmodified_wasmer8.wasmu"));
    (engine, module)
}

/// The CPython standard library tree every world's VFS is layered over. Wake
/// must decode against the same base as hibernate, because clean base files
/// are stored by path, not by content.
fn rootfs() -> Arc<BaseMemFs> {
    BaseMemFs::load_from_host_dir(&fixtures_dir().join("python313-rootfs"), &[])
}

fn run(exec: &mut PyWorldExecutor, code: &str) -> String {
    let (rc, out) = exec.exec_python(code);
    assert_eq!(rc, 0, "guest failed on `{code}`: {out}");
    out
}

fn fingerprint(exec: &mut PyWorldExecutor) -> String {
    run(exec, "print('FP|' + _fp(), flush=True)")
        .lines()
        .find_map(|l| l.strip_prefix("FP|"))
        .expect("FP line")
        .trim()
        .to_string()
}

fn request(exec: &mut PyWorldExecutor, k: usize) -> String {
    run(exec, &format!("print(_request({k}), flush=True)"))
        .trim()
        .to_string()
}

fn hex32(d: &[u8; 32]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_hex32(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex digest");
    }
    out
}

fn encode(ctx: &PySlotContext) -> Result<Vec<u8>, String> {
    ctx.encode()
}

/// The full state hash: Python-level fingerprint, raw linear memory and the
/// encoded WASIX kernel context (VFS, descriptors, clock, RNG).
fn slot_state_sha(slot: &WorldSlot<PySlotContext>) -> String {
    let mut h = Sha256::new();
    h.update(slot.memory().as_slice());
    h.update(slot.context().encode().expect("encode context"));
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn wake(
    engine: &Engine,
    fs: &Arc<BaseMemFs>,
    path: &Path,
    expected: [u8; 32],
    verification: WakeVerification,
) -> WorldSlot<PySlotContext> {
    wake_over(engine, fs, path, None, expected, verification)
}

/// Wake a full image, or a delta image over `base`.
fn wake_over(
    engine: &Engine,
    fs: &Arc<BaseMemFs>,
    path: &Path,
    base: Option<&HibernationBaseImage>,
    expected: [u8; 32],
    verification: WakeVerification,
) -> WorldSlot<PySlotContext> {
    wake_with(engine, fs, path, base, expected, verification, true)
}

/// As `wake_over`, choosing whether the whole image is prefetched in the
/// background.
fn wake_with(
    engine: &Engine,
    fs: &Arc<BaseMemFs>,
    path: &Path,
    base: Option<&HibernationBaseImage>,
    expected: [u8; 32],
    verification: WakeVerification,
    prefetch: bool,
) -> WorldSlot<PySlotContext> {
    let options = WakeOptions {
        expected_world_state_digest: Some(expected),
        verification,
        reservation_override: Some(mk_pages(PY_MAX_PAGES)),
        prefetch,
        ..WakeOptions::default()
    };
    let fs = Arc::clone(fs);
    let decode = move |b: &[u8]| PySlotContext::decode(fs, b);
    match base {
        None => WorldSlot::wake_from_file(engine, path, &options, decode),
        Some(base) => WorldSlot::wake_delta_from_file(engine, path, base, &options, decode),
    }
    .expect("wake world")
}

/// Mean of `after[i] - before[i]`.
fn mean_gap(after: &[f64], before: &[f64]) -> f64 {
    after.iter().zip(before).map(|(a, b)| a - b).sum::<f64>() / after.len() as f64
}

fn allocated_bytes(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).expect("image metadata").blocks() * 512
}

/// Time one hibernation written to a scratch path, then delete it.
fn timed_scratch(f: impl FnOnce(&Path) -> HibernationReceipt, path: &Path) -> f64 {
    let t = Instant::now();
    f(path);
    let elapsed = ms(t);
    let _ = fs::remove_file(path);
    elapsed
}

fn load_average() -> [f64; 3] {
    let mut avg = [0f64; 3];
    // SAFETY: the buffer holds exactly three doubles as getloadavg requires.
    unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
    avg
}

fn stats(mut v: Vec<f64>) -> serde_json::Value {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| v[(((v.len() - 1) as f64) * p).round() as usize];
    serde_json::json!({
        "n": v.len(),
        "p50_ms": pct(0.50),
        "p95_ms": pct(0.95),
        "p99_ms": pct(0.99),
        "mean_ms": v.iter().sum::<f64>() / v.len() as f64,
        "min_ms": v[0],
        "max_ms": v[v.len() - 1],
    })
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn mib(b: i64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

/// Boot CPython, load the workload and return an executor plus the clean base.
fn boot(
    engine: &Engine,
    module: &Module,
    fs: &Arc<BaseMemFs>,
) -> (PyWorldExecutor, WorldSlot<PySlotContext>, f64) {
    let t = Instant::now();
    let fs = Arc::clone(fs);
    let mut pool = ThreadWorldPool::new(engine, module);
    let mut master = pool.boot_golden_master(fs, 20261217);
    let (rc, out) = pool.exec_python(&mut master, WORKLOAD);
    assert_eq!(rc, 0, "workload setup failed: {out}");
    let mut exec = pool.into_world_executor(master);
    let boot_ms = ms(t);
    let base = exec.checkpoint_slot();
    run(&mut exec, "pass");
    (exec, base, boot_ms)
}

fn build_world(
    exec: &mut PyWorldExecutor,
    base: &WorldSlot<PySlotContext>,
    seed: usize,
) -> WorldSlot<PySlotContext> {
    exec.mount_slot(base);
    run(exec, &format!("_build({seed}, '{ROOT}')"));
    exec.checkpoint_slot()
}

/// Child process: build one world, hibernate it, report, then wait to be killed.
pub fn child_hibernate(path: &Path) {
    let (engine, module) = engine_and_module();
    let (mut exec, base, _) = boot(&engine, &module, &rootfs());
    let slot = build_world(&mut exec, &base, 4242);
    exec.mount_slot(&slot);
    let fp = fingerprint(&mut exec);
    let receipt = slot
        .hibernate_to_file(&engine, path, HibernateOptions::default(), encode)
        .expect("hibernate");
    println!(
        "AGT21_HIBERNATED|{}|{}|{}",
        hex32(&receipt.world_state_digest),
        fp,
        slot_state_sha(&slot)
    );
    // Stay alive holding nothing useful until the parent kills this process.
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Child process: wake a world written by another (killed) process.
pub fn child_wake(path: &Path, digest_hex: &str) {
    let t_total = Instant::now();
    let t = Instant::now();
    let (engine, module) = {
        let dir = fixtures_dir();
        let (e, m, _, _) = build_engine_and_module(
            &dir.join("python313_unmodified.wasm"),
            &dir.join("python313_unmodified_wasmer8.wasmu"),
        );
        (e, m)
    };
    let load_ms = ms(t);
    let t = Instant::now();
    let fs = rootfs();
    let rootfs_ms = ms(t);
    let t = Instant::now();
    let pool = ThreadWorldPool::new(&engine, &module);
    let mut exec = pool.into_blank_world_executor(Arc::clone(&fs));
    let executor_ms = ms(t);
    let (phys0, rss0) = query_process_memory_bytes();
    let t = Instant::now();
    let slot = wake(
        &engine,
        &fs,
        path,
        parse_hex32(digest_hex),
        WakeVerification::Metadata,
    );
    let wake_ms = ms(t);
    let t = Instant::now();
    exec.mount_slot(&slot);
    let mount_ms = ms(t);
    let t = Instant::now();
    let resp = request(&mut exec, 7);
    let request_ms = ms(t);
    let (phys1, rss1) = query_process_memory_bytes();
    let total_ms = ms(t_total);
    let state = slot_state_sha(&slot);
    // Fingerprint the world as it was before the request: wake again.
    let again = wake(
        &engine,
        &fs,
        path,
        parse_hex32(digest_hex),
        WakeVerification::Full,
    );
    exec.mount_slot(&again);
    let fp = fingerprint(&mut exec);
    println!(
        "AGT21_WOKE|{load_ms:.3}|{rootfs_ms:.3}|{executor_ms:.3}|{wake_ms:.3}|{mount_ms:.3}|{request_ms:.3}|{total_ms:.3}|{}|{}|{fp}|{state}|{resp}",
        phys1 as i64 - phys0 as i64,
        rss1 as i64 - rss0 as i64,
    );
}

fn restart_check() -> serde_json::Value {
    let exe = std::env::current_exe().expect("current exe");
    let path = image_dir().join("restart.whib");
    let _ = fs::remove_file(&path);
    let mut child = Command::new(&exe)
        .args(["--agt21-child-hibernate"])
        .arg(&path)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn hibernating child");
    let stdout = child.stdout.take().expect("child stdout");
    let line = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .find(|l| l.starts_with("AGT21_HIBERNATED|"))
        .expect("hibernated line");
    child.kill().expect("SIGKILL the hibernating process");
    let status = child.wait().expect("reap child");
    let parts: Vec<&str> = line.split('|').collect();
    let (digest, fp_before, state_before) = (parts[1], parts[2], parts[3]);
    let out = Command::new(&exe)
        .arg("--agt21-child-wake")
        .arg(&path)
        .arg(digest)
        .output()
        .expect("spawn waking child");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "wake child failed: {text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line = text
        .lines()
        .find(|l| l.starts_with("AGT21_WOKE|"))
        .expect("woke line");
    let p: Vec<&str> = line.split('|').collect();
    let f = |i: usize| p[i].parse::<f64>().expect("number");
    serde_json::json!({
        "first_process_killed_with_sigkill": !status.success(),
        "fresh_process_wasmu_load_ms": f(1),
        "fresh_process_rootfs_load_ms": f(2),
        "fresh_process_blank_executor_ms": f(3),
        "fresh_process_wake_ms": f(4),
        "fresh_process_mount_ms": f(5),
        "fresh_process_first_request_ms": f(6),
        "fresh_process_total_ms": f(7),
        "fresh_process_wake_plus_mount_plus_request_ms": f(4) + f(5) + f(6),
        "fresh_process_phys_footprint_delta_after_first_request_mib": mib(p[8].parse().unwrap()),
        "fresh_process_rss_delta_after_first_request_mib": mib(p[9].parse().unwrap()),
        "python_fingerprint_sha256_before_kill": fp_before,
        "python_fingerprint_sha256_after_restart": p[10],
        "full_state_sha256_before_kill": state_before,
        "full_state_sha256_after_restart": p[11],
        "python_fingerprint_matches": fp_before == p[10],
        "full_state_matches": state_before == p[11],
        "first_response": p[12..].join("|"),
    })
}

/// Ask for the highest scheduling class a process may give itself, as a
/// runtime's wake path would, so other jobs on the machine cannot hold a
/// timed wake off the CPU. Returns the class that is in effect.
fn raise_priority() -> &'static str {
    #[cfg(target_os = "macos")]
    // SAFETY: changes only the calling thread's scheduling class.
    if unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    } == 0
    {
        return "macOS QOS_CLASS_USER_INTERACTIVE";
    }
    "default"
}

pub fn run_agt21_benchmark(out: &Path) {
    let priority = raise_priority();
    let load_before = load_average();
    let (engine, module) = engine_and_module();
    let fs = rootfs();
    let (mut exec, base, boot_ms) = boot(&engine, &module, &fs);
    let dir = image_dir();

    // 1. Build distinct worlds and keep them live in RAM.
    let (phys_base, rss_base) = query_process_memory_bytes();
    let mut build_ms = Vec::new();
    let mut slots = Vec::new();
    for seed in 0..WORLDS {
        let t = Instant::now();
        slots.push(build_world(&mut exec, &base, seed + 1));
        build_ms.push(ms(t));
    }
    exec.mount_slot(&base);

    // Reference fingerprints and full-state hashes before hibernation.
    let mut fps = Vec::new();
    let mut states = Vec::new();
    let mut live_first_request = Vec::new();
    for slot in &slots {
        exec.mount_slot(slot);
        fps.push(fingerprint(&mut exec));
        states.push(slot_state_sha(slot));
        let t = Instant::now();
        exec.mount_slot(slot);
        request(&mut exec, 7);
        live_first_request.push(ms(t));
    }
    exec.mount_slot(&base);

    // 2. Hibernate every world and drop it from memory.
    let mut receipts: Vec<HibernationReceipt> = Vec::new();
    let mut hibernate_ms = Vec::new();
    let mut hibernate_nosync_ms = Vec::new();
    let nosync = HibernateOptions {
        durable: false,
        ..HibernateOptions::default()
    };
    for (i, slot) in slots.iter().enumerate() {
        let path = dir.join(format!("world-{i:02}.whib"));
        let t = Instant::now();
        receipts.push(
            slot.hibernate_to_file(&engine, &path, HibernateOptions::default(), encode)
                .expect("hibernate"),
        );
        hibernate_ms.push(ms(t));
        let scratch = dir.join(format!("nodurable-{i:02}.whib"));
        let t = Instant::now();
        slot.hibernate_to_file(&engine, &scratch, nosync, encode)
            .expect("hibernate without fsync");
        hibernate_nosync_ms.push(ms(t));
        let _ = fs::remove_file(&scratch);
    }

    // 2b. Delta images: only the host pages that differ from the image of
    //     the base world every agent was started from.
    let base_path = dir.join("base.whib");
    let base_receipt = base
        .hibernate_to_file(&engine, &base_path, HibernateOptions::default(), encode)
        .expect("base image");
    let base_image = HibernationBaseImage::open(&engine, &base_path).expect("open base");
    let mut delta_receipts: Vec<HibernationReceipt> = Vec::new();
    let mut delta_ms = Vec::new();
    let mut delta_nosync_ms = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        let path = dir.join(format!("delta-{i:02}.whib"));
        let t = Instant::now();
        delta_receipts.push(
            slot.hibernate_delta_to_file(
                &engine,
                &base_image,
                &path,
                HibernateOptions::default(),
                encode,
            )
            .expect("delta hibernate"),
        );
        delta_ms.push(ms(t));
        let scratch = dir.join(format!("scratch-{i:02}.whib"));
        delta_nosync_ms.push(timed_scratch(
            |p| {
                slot.hibernate_delta_to_file(&engine, &base_image, p, nosync, encode)
                    .expect("delta without fsync")
            },
            &scratch,
        ));
    }
    let used_bytes = slots[0].memory().byte_len() as u64;
    let (phys_live, rss_live) = query_process_memory_bytes();
    drop(slots);
    let (phys_idle, rss_idle) = query_process_memory_bytes();
    let allocated: Vec<u64> = receipts.iter().map(|r| allocated_bytes(&r.path)).collect();
    let delta_allocated: Vec<u64> = delta_receipts
        .iter()
        .map(|r| allocated_bytes(&r.path))
        .collect();

    // 3. Correctness: wake every world in mixed order and compare full state.
    let order: Vec<usize> = (0..WORLDS).map(|i| (i * 7 + 3) % WORLDS).collect();
    let mut fp_ok = true;
    let mut state_ok = true;
    for &i in &order {
        let slot = wake(
            &engine,
            &fs,
            &receipts[i].path,
            receipts[i].world_state_digest,
            WakeVerification::Full,
        );
        state_ok &= slot_state_sha(&slot) == states[i];
        exec.mount_slot(&slot);
        fp_ok &= fingerprint(&mut exec) == fps[i];
    }
    exec.mount_slot(&base);

    // 4. Warm-cache wake latency, mixed order, repeated rounds.
    let mut t_wake = Vec::new();
    let mut t_wake_full = Vec::new();
    let mut t_mount = Vec::new();
    let mut t_first_instr = Vec::new();
    let mut t_first_req = Vec::new();
    let mut resident_after_wake = Vec::new();
    let mut resident_after_req = Vec::new();
    for round in 0..WAKE_ROUNDS {
        for k in 0..WORLDS {
            let i = (k * 5 + round) % WORLDS;
            let r = &receipts[i];
            let (p0, _) = query_process_memory_bytes();
            let t0 = Instant::now();
            let slot = wake(
                &engine,
                &fs,
                &r.path,
                r.world_state_digest,
                WakeVerification::Metadata,
            );
            t_wake.push(ms(t0));
            let tm = Instant::now();
            exec.mount_slot(&slot);
            t_mount.push(ms(tm));
            let (p1, _) = query_process_memory_bytes();
            run(&mut exec, "pass");
            t_first_instr.push(ms(t0));
            request(&mut exec, 7 + round);
            t_first_req.push(ms(t0));
            let (p2, _) = query_process_memory_bytes();
            resident_after_wake.push(p1 as f64 - p0 as f64);
            resident_after_req.push(p2 as f64 - p0 as f64);
            exec.mount_slot(&base);
            drop(slot);
            if round == 0 {
                let t = Instant::now();
                let _ = wake(
                    &engine,
                    &fs,
                    &r.path,
                    r.world_state_digest,
                    WakeVerification::Full,
                );
                t_wake_full.push(ms(t));
            }
        }
    }

    // 5. Cold page cache: rewrite each image through an uncached descriptor,
    //    then wake it once so every page it touches comes from the SSD.
    //    First, one learning wake: a cold image of the last world, no
    //    prefetch, a request with a different argument than the timed ones.
    //    The pages that request read from disk are the working set every
    //    timed cold wake below asks for up front. AGT21_NO_WORKING_SET=1
    //    measures the same wakes without it (the "before" run).
    let use_working_set = std::env::var_os("AGT21_NO_WORKING_SET").is_none();
    // With a working set the whole-image prefetch only competes for the disk.
    let background_prefetch = !use_working_set;
    let learn_path = dir.join("learn.whib");
    let learn_receipt = {
        let l = WORLDS - 1;
        let slot = wake(
            &engine,
            &fs,
            &receipts[l].path,
            receipts[l].world_state_digest,
            WakeVerification::Metadata,
        );
        slot.hibernate_to_file(
            &engine,
            &learn_path,
            HibernateOptions {
                drop_page_cache: true,
                ..HibernateOptions::default()
            },
            encode,
        )
        .expect("learning hibernate")
    };
    let t0 = Instant::now();
    let learn_slot = wake_with(
        &engine,
        &fs,
        &learn_path,
        None,
        learn_receipt.world_state_digest,
        WakeVerification::Metadata,
        false,
    );
    exec.mount_slot(&learn_slot);
    request(&mut exec, 5);
    let learning_wake_ms = ms(t0);
    let learned = learn_slot.working_set().expect("working set");
    exec.mount_slot(&base);
    drop(learn_slot);
    let _ = fs::remove_file(&learn_path);
    let learned_bytes: u64 = learned.iter().map(|r| r.1).sum();
    let working_set: &[(u64, u64)] = if use_working_set { &learned } else { &[] };

    //    Images are written a batch of 16 at a time and only then woken, so
    //    a timed wake does not queue behind the flush of the image just
    //    written (a real hibernated world is woken long after its write).
    let mut cold_first_req = Vec::new();
    let mut cold_wake = Vec::new();
    for batch in 0..COLD_SAMPLES / WORLDS {
        let mut written = Vec::new();
        for i in 0..WORLDS {
            let slot = wake(
                &engine,
                &fs,
                &receipts[i].path,
                receipts[i].world_state_digest,
                WakeVerification::Metadata,
            );
            let cold_path = dir.join(format!("cold-{batch:02}-{i:02}.whib"));
            let receipt = slot
                .hibernate_to_file(
                    &engine,
                    &cold_path,
                    HibernateOptions {
                        drop_page_cache: true,
                        ..HibernateOptions::default()
                    },
                    encode,
                )
                .expect("cold hibernate");
            written.push((cold_path, receipt));
        }
        for (cold_path, receipt) in &written {
            let t0 = Instant::now();
            let slot = wake_with(
                &engine,
                &fs,
                cold_path,
                None,
                receipt.world_state_digest,
                WakeVerification::Metadata,
                background_prefetch,
            );
            slot.prefetch_working_set(working_set);
            cold_wake.push(ms(t0));
            exec.mount_slot(&slot);
            request(&mut exec, 11);
            cold_first_req.push(ms(t0));
            exec.mount_slot(&base);
        }
        for (cold_path, _) in &written {
            let _ = fs::remove_file(cold_path);
        }
    }

    // 5b. Delta images: parity, warm wake and cold wake (delta and base cold).
    let mut delta_fp_ok = true;
    let mut delta_state_ok = true;
    for &i in &order {
        let slot = wake_over(
            &engine,
            &fs,
            &delta_receipts[i].path,
            Some(&base_image),
            delta_receipts[i].world_state_digest,
            WakeVerification::Full,
        );
        delta_state_ok &= slot_state_sha(&slot) == states[i];
        exec.mount_slot(&slot);
        delta_fp_ok &= fingerprint(&mut exec) == fps[i];
    }
    exec.mount_slot(&base);
    let mut d_wake = Vec::new();
    let mut d_first_req = Vec::new();
    let mut d_resident_after_wake = Vec::new();
    let mut d_resident_after_req = Vec::new();
    for round in 0..WAKE_ROUNDS {
        for k in 0..WORLDS {
            let i = (k * 5 + round) % WORLDS;
            let r = &delta_receipts[i];
            let (p0, _) = query_process_memory_bytes();
            let t0 = Instant::now();
            let slot = wake_over(
                &engine,
                &fs,
                &r.path,
                Some(&base_image),
                r.world_state_digest,
                WakeVerification::Metadata,
            );
            d_wake.push(ms(t0));
            exec.mount_slot(&slot);
            let (p1, _) = query_process_memory_bytes();
            request(&mut exec, 7 + round);
            d_first_req.push(ms(t0));
            let (p2, _) = query_process_memory_bytes();
            d_resident_after_wake.push(p1 as f64 - p0 as f64);
            d_resident_after_req.push(p2 as f64 - p0 as f64);
            exec.mount_slot(&base);
            drop(slot);
        }
    }
    let mut d_cold_wake = Vec::new();
    let mut d_cold_first_req = Vec::new();
    let mut d_cold_warm_base_first_req = Vec::new();
    let uncached = HibernateOptions {
        drop_page_cache: true,
        ..HibernateOptions::default()
    };
    for batch in 0..COLD_SAMPLES / WORLDS {
        // Per world: a delta written without caching for the warm-base case,
        // a second one plus a fresh uncached copy of the base (same world
        // digest) for the case where neither file is in the page cache.
        let mut written = Vec::new();
        for i in 0..WORLDS {
            let slot = wake_over(
                &engine,
                &fs,
                &delta_receipts[i].path,
                Some(&base_image),
                delta_receipts[i].world_state_digest,
                WakeVerification::Metadata,
            );
            let cold_path = dir.join(format!("cold-delta-{batch:02}-{i:02}.whib"));
            let receipt = slot
                .hibernate_delta_to_file(&engine, &base_image, &cold_path, uncached, encode)
                .expect("cold delta");
            let warm_base_path = dir.join(format!("cold-delta-b-{batch:02}-{i:02}.whib"));
            slot.hibernate_delta_to_file(&engine, &base_image, &warm_base_path, uncached, encode)
                .expect("cold delta over warm base");
            let cold_base = dir.join(format!("cold-base-{batch:02}-{i:02}.whib"));
            base.hibernate_to_file(&engine, &cold_base, uncached, encode)
                .expect("cold base");
            written.push((cold_path, warm_base_path, cold_base, receipt));
        }
        for (cold_path, warm_base_path, cold_base, receipt) in &written {
            // A cold delta over the shared, warm base (the usual case).
            let t0 = Instant::now();
            let slot = wake_with(
                &engine,
                &fs,
                warm_base_path,
                Some(&base_image),
                receipt.world_state_digest,
                WakeVerification::Metadata,
                background_prefetch,
            );
            slot.prefetch_working_set(working_set);
            exec.mount_slot(&slot);
            request(&mut exec, 11);
            d_cold_warm_base_first_req.push(ms(t0));
            exec.mount_slot(&base);
            drop(slot);
            // Cold delta and cold base; the timed part includes opening the
            // base, as a new worker would.
            let t0 = Instant::now();
            let cold_image = HibernationBaseImage::open(&engine, cold_base).expect("cold base");
            let slot = wake_with(
                &engine,
                &fs,
                cold_path,
                Some(&cold_image),
                receipt.world_state_digest,
                WakeVerification::Metadata,
                background_prefetch,
            );
            slot.prefetch_working_set(working_set);
            d_cold_wake.push(ms(t0));
            exec.mount_slot(&slot);
            request(&mut exec, 11);
            d_cold_first_req.push(ms(t0));
            exec.mount_slot(&base);
        }
        for (cold_path, warm_base_path, cold_base, _) in &written {
            for p in [cold_path, warm_base_path, cold_base] {
                let _ = fs::remove_file(p);
            }
        }
    }

    // 6. Steady state after wake vs. a world that never left RAM.
    let probe = wake(
        &engine,
        &fs,
        &receipts[0].path,
        receipts[0].world_state_digest,
        WakeVerification::Metadata,
    );
    exec.mount_slot(&probe);
    request(&mut exec, 99);
    let mut after_wake = Vec::new();
    for k in 0..STEADY_REQUESTS {
        let t = Instant::now();
        request(&mut exec, 100 + k);
        after_wake.push(ms(t));
    }
    // The same world rebuilt from scratch and never hibernated, same requests.
    let in_ram = build_world(&mut exec, &base, 1);
    exec.mount_slot(&in_ram);
    request(&mut exec, 99);
    let mut in_ram_req = Vec::new();
    for k in 0..STEADY_REQUESTS {
        let t = Instant::now();
        request(&mut exec, 100 + k);
        in_ram_req.push(ms(t));
    }
    exec.mount_slot(&base);
    drop((probe, in_ram));

    // 7. ENG-08 WCHK restore of the same world (reads and decompresses everything).
    let wchk_slot = wake(
        &engine,
        &fs,
        &receipts[0].path,
        receipts[0].world_state_digest,
        WakeVerification::Metadata,
    );
    let wchk_path = dir.join("world-00.wchk");
    let archive = WorldCheckpointArchive::capture(
        &wchk_slot,
        &engine,
        CheckpointCompression::Lz4Fast,
        encode,
    )
    .expect("capture wchk");
    archive.save_to_file(&wchk_path).expect("save wchk");
    drop((wchk_slot, archive));
    let mut wchk_req = Vec::new();
    for k in 0..WORLDS {
        let t0 = Instant::now();
        let a = WorldCheckpointArchive::load_from_file(&wchk_path).expect("load wchk");
        let fsc = Arc::clone(&fs);
        let slot = a
            .restore(&engine, Some(mk_pages(PY_MAX_PAGES)), move |b| {
                PySlotContext::decode(fsc, b)
            })
            .expect("restore wchk");
        exec.mount_slot(&slot);
        request(&mut exec, 7 + k);
        wchk_req.push(ms(t0));
        exec.mount_slot(&base);
    }
    let wchk_bytes = fs::metadata(&wchk_path).expect("wchk").len();

    // 8. Fresh process after the writer was killed.
    let restart = restart_check();
    let load_after = load_average();

    let n = WORLDS as i64;
    let live_phys_per_world = (phys_live as i64 - phys_base as i64) / n;
    let live_rss_per_world = (rss_live as i64 - rss_base as i64) / n;
    let released_phys_per_world = (phys_live as i64 - phys_idle as i64) / n;
    let released_rss_per_world = (rss_live as i64 - rss_idle as i64) / n;
    let wake_stats = stats(t_first_req.clone());
    let p99_first_req = wake_stats["p99_ms"].as_f64().unwrap();
    let cold_stats = stats(cold_first_req);
    let p99_cold_first_req = cold_stats["p99_ms"].as_f64().unwrap();
    let memory_json = serde_json::json!({
        "live_worlds_phys_footprint_delta_per_world_bytes": live_phys_per_world,
        "live_worlds_rss_delta_per_world_bytes": live_rss_per_world,
        "released_on_hibernate_phys_footprint_per_world_bytes": released_phys_per_world,
        "released_on_hibernate_rss_per_world_bytes": released_rss_per_world,
        "process_phys_footprint_with_worlds_live_bytes": phys_live,
        "process_phys_footprint_with_worlds_hibernated_bytes": phys_idle,
        "process_phys_footprint_before_building_worlds_bytes": phys_base,
        "host_handle_bytes_per_hibernated_world": std::mem::size_of::<HibernationReceipt>() + receipts[0].path.as_os_str().len(),
        "phys_footprint_growth_wake_plus_mount_mean_bytes": resident_after_wake.iter().sum::<f64>() / resident_after_wake.len() as f64,
        "phys_footprint_growth_after_first_request_mean_bytes": resident_after_req.iter().sum::<f64>() / resident_after_req.len() as f64,
        "growth_from_mount_to_first_request_mean_bytes": mean_gap(&resident_after_req, &resident_after_wake),
        "counters": crate::process_memory::COUNTERS,
        "note": "growth is measured from a point where the base world is mounted; on Linux, mounting the woken world releases the base's resident pages first, so growth from wake can be negative. growth_from_mount_to_first_request isolates what the first request makes resident. macOS phys_footprint does not count clean file-backed pages; Linux PSS/RSS do",
    });
    let delta_images_json = serde_json::json!({
        "base_image_file_bytes": base_receipt.file_bytes,
        "base_image_allocated_disk_bytes_shared_by_all_worlds": allocated_bytes(&base_path),
        "base_linear_memory_bytes": base.memory().byte_len(),
        "host_page_bytes": wasmer_engine::host_page_size(),
        "delta_file_bytes_per_world_mean": delta_receipts.iter().map(|r| r.file_bytes).sum::<u64>() as f64 / n as f64,
        "delta_allocated_disk_bytes_per_world_mean": delta_allocated.iter().sum::<u64>() as f64 / n as f64,
        "delta_stored_4k_chunks_world_00": delta_receipts[0].non_zero_chunks,
        "delta_header_and_metadata_bytes": delta_receipts[0].header_bytes,
        "hibernate_durable_fsync_ms": stats(delta_ms),
        "hibernate_without_fsync_ms": stats(delta_nosync_ms),
        "warm_wake_metadata_verified_ms": stats(d_wake),
        "warm_wake_to_first_completed_request_ms": stats(d_first_req.clone()),
        "cold_delta_warm_base_wake_to_first_completed_request_ms": stats(d_cold_warm_base_first_req),
        "cold_delta_cold_base_open_plus_wake_ms": stats(d_cold_wake),
        "cold_delta_cold_base_open_to_first_completed_request_ms": stats(d_cold_first_req),
        "cold_method": "delta and a base copy both written through F_NOCACHE descriptors; timed from opening the base to the first completed request",
        "phys_footprint_growth_wake_plus_mount_mean_bytes": d_resident_after_wake.iter().sum::<f64>() / d_resident_after_wake.len() as f64,
        "phys_footprint_growth_after_first_request_mean_bytes": d_resident_after_req.iter().sum::<f64>() / d_resident_after_req.len() as f64,
        "growth_from_mount_to_first_request_mean_bytes": mean_gap(&d_resident_after_req, &d_resident_after_wake),
        "python_fingerprint_sha256_parity_all_worlds": delta_fp_ok,
        "full_state_sha256_parity_all_worlds": delta_state_ok,
        "world_digest_equals_full_image_digest": delta_receipts.iter().zip(&receipts).all(|(d, f)| d.world_state_digest == f.world_state_digest),
    });
    let json = serde_json::json!({
        "load_average_before": load_before,
        "load_average_after": load_after,
        "workload": "CPython 3.13 WASIX (unmodified python313.wasm), 30,000-entry dict heap, SQLite 2,000 rows + uncommitted transaction on the guest VFS, open append-mode log file, seeded RNG",
        "worlds": WORLDS,
        "boot_and_load_workload_ms": boot_ms,
        "cold_build_one_world_ms": stats(build_ms),
        "linear_memory_bytes_per_world": used_bytes,
        "image_file_bytes_per_world": receipts[0].file_bytes,
        "image_allocated_disk_bytes_per_world_mean": allocated.iter().sum::<u64>() as f64 / allocated.len() as f64,
        "image_header_and_metadata_bytes": receipts[0].header_bytes,
        "image_non_zero_4k_chunks": receipts[0].non_zero_chunks,
        "hibernate_durable_fsync_ms": stats(hibernate_ms),
        "hibernate_without_fsync_ms": stats(hibernate_nosync_ms),
        "memory": memory_json,
        "warm_page_cache": {
            "wake_metadata_verified_ms": stats(t_wake),
            "wake_fully_verified_ms": stats(t_wake_full),
            "mount_ms": stats(t_mount),
            "wake_to_first_executed_python_statement_ms": stats(t_first_instr),
            "wake_to_first_completed_request_ms": wake_stats,
        },
        "cold_page_cache": {
            "method": "16 images at a time are rewritten through F_NOCACHE descriptors, then each is woken once; the wake time includes asking for the learned working set",
            "wake_metadata_verified_ms": stats(cold_wake),
            "wake_to_first_completed_request_ms": cold_stats,
            "samples": COLD_SAMPLES,
            "working_set": {
                "used": use_working_set,
                "whole_image_background_prefetch": background_prefetch,
                "learned_from": "one cold wake of the last world with no prefetch, request argument 5 (timed wakes use 11)",
                "learning_wake_to_first_completed_request_ms": learning_wake_ms,
                "ranges": learned.len(),
                "bytes": learned_bytes,
            },
        },
        "steady_state": {
            "requests_after_wake_ms": stats(after_wake),
            "requests_on_world_never_hibernated_ms": stats(in_ram_req),
        },
        "baselines_same_process": {
            "kept_live_in_ram_mount_plus_first_request_ms": stats(live_first_request),
            "eng08_wchk_lz4_load_restore_mount_first_request_ms": stats(wchk_req),
            "eng08_wchk_lz4_file_bytes": wchk_bytes,
        },
        "durability": "durable mode flushes the image and its directory with File::sync_all, which Rust's standard library implements as F_FULLFSYNC on macOS (fsync on Linux); hibernate_durable_fsync_ms therefore already includes the drive-cache flush",
        "delta_images": delta_images_json,
        "process_restart": restart,
        "correctness": {
            "python_fingerprint_sha256_parity_all_worlds": fp_ok,
            "full_state_sha256_parity_all_worlds": state_ok,
            "reference_python_fingerprint_world_00": fps[0],
            "reference_full_state_sha256_world_00": states[0],
            "wake_order": order,
        },
        "meets_10ms_p99_warm": p99_first_req < 10.0,
        "meets_10ms_p99_cold": p99_cold_first_req < 10.0,
        "thread_priority": priority,
    });
    fs::write(out, serde_json::to_string_pretty(&json).expect("json")).expect("write results");
    println!("{}", serde_json::to_string_pretty(&json).expect("json"));
    let _ = fs::remove_file(&base_path);
    for r in receipts.iter().chain(&delta_receipts) {
        let _ = fs::remove_file(&r.path);
    }
    let _ = fs::remove_file(&wchk_path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmer_engine::HibernationError;

    /// Real CPython worlds: hibernation releases their memory, every world
    /// wakes with identical state in mixed order, and damaged images are
    /// refused with typed errors. Needs the OmniWorld CPython fixtures.
    #[test]
    #[ignore = "needs UNIFIED_OMNI_FIXTURES"]
    fn cpython_worlds_hibernate_and_wake_with_identical_state() {
        let (engine, module) = engine_and_module();
        let fs = rootfs();
        let (mut exec, base, _) = boot(&engine, &module, &fs);
        let dir = tempfile::tempdir().expect("temp dir");
        let mut worlds = Vec::new();
        for seed in 1..=3 {
            let slot = build_world(&mut exec, &base, seed);
            exec.mount_slot(&slot);
            let fp = fingerprint(&mut exec);
            exec.mount_slot(&base);
            let state = slot_state_sha(&slot);
            worlds.push((slot, fp, state));
        }
        let (live, _) = query_process_memory_bytes();
        let base_path = dir.path().join("base.whib");
        base.hibernate_to_file(&engine, &base_path, HibernateOptions::default(), encode)
            .expect("base image");
        let base_image = HibernationBaseImage::open(&engine, &base_path).expect("open base");
        let mut images = Vec::new();
        let mut deltas = Vec::new();
        for (i, (slot, fp, state)) in worlds.drain(..).enumerate() {
            let path = dir.path().join(format!("w{i}.whib"));
            let r = slot
                .hibernate_to_file(&engine, &path, HibernateOptions::default(), encode)
                .expect("hibernate");
            let delta = dir.path().join(format!("d{i}.whib"));
            let d = slot
                .hibernate_delta_to_file(
                    &engine,
                    &base_image,
                    &delta,
                    HibernateOptions::default(),
                    encode,
                )
                .expect("delta hibernate");
            assert!(
                d.file_bytes < r.file_bytes,
                "a delta stores less than a full image"
            );
            deltas.push(d);
            images.push((r, fp, state));
        }
        let (idle, _) = query_process_memory_bytes();
        assert!(
            live.saturating_sub(idle) > 3 * 16 * 1024 * 1024,
            "hibernating three worlds released only {} bytes",
            live.saturating_sub(idle)
        );

        for &i in &[2usize, 0, 1, 0] {
            let (r, fp, state) = &images[i];
            let slot = wake(
                &engine,
                &fs,
                &r.path,
                r.world_state_digest,
                WakeVerification::Full,
            );
            assert_eq!(&slot_state_sha(&slot), state, "full state of world {i}");
            exec.mount_slot(&slot);
            assert_eq!(&fingerprint(&mut exec), fp, "python state of world {i}");
            assert!(request(&mut exec, 5).starts_with("R|5|"));
            exec.mount_slot(&base);
            let d = &deltas[i];
            let slot = wake_over(
                &engine,
                &fs,
                &d.path,
                Some(&base_image),
                d.world_state_digest,
                WakeVerification::Full,
            );
            assert_eq!(
                &slot_state_sha(&slot),
                state,
                "delta full state of world {i}"
            );
            exec.mount_slot(&slot);
            assert_eq!(
                &fingerprint(&mut exec),
                fp,
                "delta python state of world {i}"
            );
            exec.mount_slot(&base);
        }

        let (r, _, _) = &images[0];
        let bytes = fs::read(&r.path).expect("read image");
        let short = dir.path().join("short.whib");
        fs::write(&short, &bytes[..bytes.len() / 2]).expect("write short");
        let decode_fs = Arc::clone(&fs);
        let err = WorldSlot::wake_from_file(&engine, &short, &WakeOptions::default(), move |b| {
            PySlotContext::decode(Arc::clone(&decode_fs), b)
        })
        .err()
        .expect("truncated image must be refused");
        assert!(matches!(err, HibernationError::Truncated { .. }), "{err}");

        let mut flipped = bytes.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 0xFF;
        let bad = dir.path().join("flipped.whib");
        fs::write(&bad, &flipped).expect("write flipped");
        let decode_fs = Arc::clone(&fs);
        let options = WakeOptions {
            verification: WakeVerification::Full,
            ..WakeOptions::default()
        };
        let err = WorldSlot::wake_from_file(&engine, &bad, &options, move |b| {
            PySlotContext::decode(Arc::clone(&decode_fs), b)
        })
        .err()
        .expect("damaged memory must be refused by a full check");
        assert!(matches!(err, HibernationError::Corrupt(_)), "{err}");
    }
}
