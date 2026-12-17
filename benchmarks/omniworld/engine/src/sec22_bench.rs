//! SEC-22 Gate 3: one guest process per trial, with or without the outer jail.
//!
//! Run only from `benchmarks/security/outer_jail.py` inside a disposable Linux
//! guest. The jail cannot be removed once applied, so the driver alternates
//! jailed and unjailed processes (A B B A) on the same kernel and binary.
//! Each process prints `SEC22_<NAME> <json>` lines on stdout.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use sha2::{Digest, Sha256};
use wasmer_compiler::CompilerConfig;
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::sys::NativeEngineExt;
use wasmer_engine::{Engine, Instance, Module, Store, TypedFunction, imports};
use wasmer_types::Pages;
use wasmer_types::target::Target;
use wasmer_vm::CowMemoryBuffer;

use crate::eng06_bench::{
    ArenaDynamicTunables, FORGE_IO_OFFSET, ForgeIO, MmapArena, N_WEIGHTS, N_WEIGHTS_PAD,
    populate_workcell, rsym,
};
use crate::query_process_memory_bytes;

const FORGE_EPISODES: u32 = 2048;
const FILE_ITERATIONS: usize = 2000;
const FILE_BYTES: usize = 16 * 1024;
const MMAP_SAMPLES: usize = 200;
const MMAP_PAIRS_PER_SAMPLE: usize = 100;
const CACHE_LOADS: usize = 20;
const COW_FORKS: usize = 32;
const COW_REWINDS: usize = 5001;

fn emit(name: &str, value: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "SEC22_{name} {value}");
    let _ = out.flush();
}

fn ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn memory(stage: &str) {
    let (pss, rss) = query_process_memory_bytes();
    emit(
        "MEM",
        json!({"stage": stage, "linux_pss_bytes": pss, "linux_rss_bytes": rss}),
    );
}

fn fail(message: String) -> ! {
    emit("ERROR", json!({ "message": message }));
    std::process::exit(2);
}

fn forge(dir: &Path, scratch: &Path) {
    let wasm =
        fs::read(dir.join("forge_arm.wasm")).unwrap_or_else(|e| fail(format!("read forge: {e}")));
    let wasm_sha = hex(&Sha256::digest(&wasm));
    let arena = Arc::new(MmapArena::new(1));
    let target = Target::default();
    let compiler = Cranelift::default();
    let features = compiler.supported_features_for_target(&target);
    let mut engine = Engine::new(Box::new(compiler), target, features);
    engine.set_tunables(ArenaDynamicTunables::new(arena.clone()));
    let mut store = Store::new(engine);

    // Cranelift JIT under the jail: mmap RW, write code, mprotect RX.
    let t = Instant::now();
    let module = Module::new(&store, &wasm).unwrap_or_else(|e| fail(format!("compile forge: {e}")));
    let compile_ns = ns(t);

    // Artifact cache write and read in the read-write scratch directory.
    let cache = scratch.join("forge.wasmu");
    let t = Instant::now();
    module
        .serialize_to_file(&cache)
        .unwrap_or_else(|e| fail(format!("serialize: {e}")));
    let serialize_ns = ns(t);
    let mut load_ns = Vec::with_capacity(CACHE_LOADS);
    let mut loaded = None;
    for _ in 0..CACHE_LOADS {
        let t = Instant::now();
        // SAFETY: the artifact was produced by this process a moment ago in a
        // private directory that only this process can write.
        let m = unsafe { Module::deserialize_from_file(&store, &cache) }
            .unwrap_or_else(|e| fail(format!("deserialize: {e}")));
        load_ns.push(ns(t));
        loaded = Some(m);
    }
    let module = loaded.unwrap_or(module);

    let instance = Instance::new(&mut store, &module, &imports! {})
        .unwrap_or_else(|e| fail(format!("instantiate: {e}")));
    let episode: TypedFunction<(), i32> = instance
        .exports
        .get_typed_function(&store, "episode")
        .unwrap_or_else(|e| fail(format!("export: {e}")));
    let mut weights = [[0.0f32; N_WEIGHTS_PAD]; 100];
    let mut seed: u32 = 424_242;
    for w in 0..N_WEIGHTS {
        let v = 0.02 * rsym(&mut seed);
        for row in weights.iter_mut() {
            row[w] = v;
        }
    }
    let base = arena.base;
    let mut run = |id: u32, store: &mut Store| -> (i32, ForgeIO) {
        // SAFETY: the arena slot is the instance's linear memory (one 64 KiB
        // page reserved by MmapArena) and ForgeIO fits at FORGE_IO_OFFSET.
        unsafe {
            let io = &mut *(base.add(FORGE_IO_OFFSET) as *mut ForgeIO);
            populate_workcell(io, id, &weights[(id % 100) as usize]);
        }
        let ret = episode
            .call(store)
            .unwrap_or_else(|e| fail(format!("episode {id}: {e}")));
        // SAFETY: as above; the guest finished writing before returning.
        (ret, unsafe {
            *(base.add(FORGE_IO_OFFSET) as *const ForgeIO)
        })
    };
    for id in 0..256 {
        run(id, &mut store);
    }
    let mut samples = Vec::with_capacity(FORGE_EPISODES as usize);
    let mut digest = Sha256::new();
    let t_all = Instant::now();
    for id in 0..FORGE_EPISODES {
        let t = Instant::now();
        let (ret, io) = run(id, &mut store);
        samples.push(ns(t));
        if ret as u32 != id {
            fail(format!("episode {id} returned {ret}"));
        }
        for value in [
            io.substeps,
            io.solved,
            io.fault,
            io.reward.to_bits(),
            io.peak_force_n.to_bits(),
        ] {
            digest.update(value.to_le_bytes());
        }
    }
    let total_ns = ns(t_all);
    emit(
        "FORGE",
        json!({
            "wasm_sha256": wasm_sha,
            "compile_ns": compile_ns,
            "serialize_ns": serialize_ns,
            "cache_load_ns": load_ns,
            "episode_ns": samples,
            "episodes": FORGE_EPISODES,
            "total_ns": total_ns,
            "output_sha256": hex(&digest.finalize()),
        }),
    );
}

fn file_io(scratch: &Path) {
    let mut payload = vec![0u8; FILE_BYTES];
    let mut x = 0x1234_5678u32;
    for b in payload.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    let mut samples = Vec::with_capacity(FILE_ITERATIONS);
    let mut digest = Sha256::new();
    let mut buf = Vec::with_capacity(FILE_BYTES);
    for i in 0..FILE_ITERATIONS {
        let path = scratch.join(format!("f{}.bin", i % 16));
        let t = Instant::now();
        {
            let mut f = fs::File::create(&path).unwrap_or_else(|e| fail(format!("create: {e}")));
            f.write_all(&payload)
                .unwrap_or_else(|e| fail(format!("write: {e}")));
            f.sync_all().unwrap_or_else(|e| fail(format!("fsync: {e}")));
        }
        let meta = fs::metadata(&path).unwrap_or_else(|e| fail(format!("stat: {e}")));
        buf.clear();
        fs::File::open(&path)
            .and_then(|mut f| f.read_to_end(&mut buf))
            .unwrap_or_else(|e| fail(format!("read: {e}")));
        let renamed = scratch.join("renamed.bin");
        fs::rename(&path, &renamed).unwrap_or_else(|e| fail(format!("rename: {e}")));
        fs::remove_file(&renamed).unwrap_or_else(|e| fail(format!("unlink: {e}")));
        samples.push(ns(t));
        if meta.len() != FILE_BYTES as u64 {
            fail("short file".into());
        }
        digest.update(&buf);
    }
    emit(
        "FILE_IO",
        json!({"iteration_ns": samples, "bytes": FILE_BYTES, "sha256": hex(&digest.finalize())}),
    );
}

fn mmap_pairs() {
    let mut samples = Vec::with_capacity(MMAP_SAMPLES);
    for _ in 0..MMAP_SAMPLES {
        let t = Instant::now();
        for _ in 0..MMAP_PAIRS_PER_SAMPLE {
            // SAFETY: anonymous private mapping, immediately unmapped, never
            // dereferenced.
            unsafe {
                let p = libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                if p == libc::MAP_FAILED {
                    fail("mmap failed".into());
                }
                libc::munmap(p, 4096);
            }
        }
        samples.push(ns(t) / MMAP_PAIRS_PER_SAMPLE as u64);
    }
    emit("MMAP", json!({"pair_ns": samples}));
}

fn cow() {
    let pages = Pages::try_from_pages(64).unwrap_or_else(|_| fail("pages".into()));
    let mut seed =
        CowMemoryBuffer::allocate(pages, pages).unwrap_or_else(|e| fail(format!("allocate: {e}")));
    let len = seed.byte_len();
    // SAFETY: sysconf has no memory arguments.
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
    let mut payload = vec![0x5Au8; len];
    for (i, chunk) in payload.chunks_mut(page).enumerate() {
        chunk[0] = i as u8;
    }
    let expected = hex(&Sha256::digest(&payload));
    seed.write_bytes(0, &payload)
        .unwrap_or_else(|e| fail(format!("fill: {e}")));
    let t = Instant::now();
    let parent = seed
        .fork_cow()
        .unwrap_or_else(|e| fail(format!("capture: {e}")));
    let capture_ns = ns(t);
    drop(seed);
    let mut forks = Vec::with_capacity(COW_FORKS);
    let mut branches = Vec::with_capacity(COW_FORKS);
    for _ in 0..COW_FORKS {
        let t = Instant::now();
        let branch = parent
            .fork_cow_resized(pages, pages)
            .unwrap_or_else(|e| fail(format!("fork: {e}")));
        forks.push(ns(t));
        branches.push(branch);
    }
    let mut rewinds = Vec::with_capacity(COW_REWINDS);
    let mut tracked = 0usize;
    for i in 0..COW_REWINDS {
        let branch = &mut branches[i % COW_FORKS];
        for offset in [0, len / 2, len - 1] {
            let byte = !parent.as_slice()[offset];
            branch
                .write_bytes(offset, &[byte])
                .unwrap_or_else(|e| fail(format!("write: {e}")));
        }
        let t = Instant::now();
        let count = branch
            .overwrite_dirty_from(&parent)
            .unwrap_or_else(|e| fail(format!("rewind: {e}")));
        rewinds.push(ns(t));
        tracked += usize::from(count.is_some());
        for offset in [0, len / 2, len - 1] {
            if branch.as_slice()[offset] != parent.as_slice()[offset] {
                fail(format!("rewind left byte {offset} changed"));
            }
        }
    }
    let parity = branches
        .iter()
        .all(|b| hex(&Sha256::digest(b.as_slice())) == expected)
        && hex(&Sha256::digest(parent.as_slice())) == expected;
    emit(
        "COW",
        json!({
            "capture_ns": capture_ns,
            "fork_ns": forks,
            "rewind_ns": rewinds,
            "dirty_tracked_rewinds": tracked,
            "rewinds": COW_REWINDS,
            "sha256": expected,
            "parity": parity,
        }),
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Entry point for `--sec22-bench <dir> <jail|nojail>`.
pub(crate) fn run(dir: &Path, jailed: bool) {
    let dir = dir
        .canonicalize()
        .unwrap_or_else(|e| fail(format!("dir: {e}")));
    let scratch: PathBuf = dir.join(format!("scratch-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap_or_else(|e| fail(format!("scratch: {e}")));
    memory("start");
    if jailed {
        let policy = wasmer_outer_jail::OuterJailPolicy::new()
            .with_read_only(&dir)
            .with_read_write(&scratch);
        match wasmer_outer_jail::apply(&policy) {
            Ok(report) => emit(
                "JAIL",
                json!({
                    "setup_ns": report.setup_ns,
                    "landlock_abi": report.landlock_abi,
                    "landlock_enforced": report.landlock_enforced,
                    "seccomp_instructions": report.seccomp_instructions,
                    "warnings": report.warnings,
                }),
            ),
            Err(error) => fail(format!("jail: {error}")),
        }
    }
    forge(&dir, &scratch);
    file_io(&scratch);
    mmap_pairs();
    cow();
    memory("live");
    // Under the jail the scratch directory itself cannot be removed: that
    // needs REMOVE_DIR on its read-only parent. Its contents can.
    let _ = fs::remove_file(scratch.join("forge.wasmu"));
    let removed = fs::remove_dir(&scratch).is_ok();
    emit(
        "DONE",
        json!({"jailed": jailed, "scratch_dir_removed": removed}),
    );
}

/// Entry point for `--sec22-drive <script> <jail|nojail>`.
///
/// Starts this binary as a ChronoLab worker, with or without `--jail`, sends
/// one JSON command per script line and times every reply. The driver itself
/// is never jailed. `stats` replies hold memory readings, so they are printed
/// but left out of the reply digest.
pub(crate) fn drive(script: &Path, jailed: bool) {
    let script = fs::read_to_string(script).unwrap_or_else(|e| fail(format!("script: {e}")));
    let exe = std::env::current_exe().unwrap_or_else(|e| fail(format!("current exe: {e}")));
    let mut command = Command::new(exe);
    command.arg("--chronolab");
    if jailed {
        command.arg("--jail");
    }
    let t = Instant::now();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| fail(format!("spawn worker: {e}")));
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        fail("worker pipes".into())
    };
    let mut output = BufReader::new(output);
    let mut line = String::new();
    let mut receive = |line: &mut String| {
        line.clear();
        match output.read_line(line) {
            Ok(n) if n > 0 => {}
            other => fail(format!("worker closed its output: {other:?}")),
        }
    };
    receive(&mut line);
    let setup_ns = ns(t);
    if !line.contains("\"ready\":true") {
        fail(format!("worker not ready: {line}"));
    }
    let (mut turns, mut others, mut stats) = (Vec::new(), Vec::new(), Vec::new());
    let (mut errors, mut digest) = (0usize, Sha256::new());
    let t_all = Instant::now();
    for request in script.lines().filter(|l| !l.is_empty()) {
        let t = Instant::now();
        input
            .write_all(request.as_bytes())
            .and_then(|()| input.write_all(b"\n"))
            .and_then(|()| input.flush())
            .unwrap_or_else(|e| fail(format!("send: {e}")));
        receive(&mut line);
        let elapsed = ns(t);
        errors += usize::from(!line.starts_with("{\"result\""));
        if request.starts_with("[\"stats\"") {
            stats.push(
                serde_json::from_str::<serde_json::Value>(&line).unwrap_or(serde_json::Value::Null),
            );
            continue;
        }
        digest.update(line.as_bytes());
        if request.starts_with("[\"turn\"") {
            &mut turns
        } else {
            &mut others
        }
        .push(elapsed);
    }
    let total_ns = ns(t_all);
    drop(input);
    let status = child.wait().unwrap_or_else(|e| fail(format!("wait: {e}")));
    emit(
        "WORKER",
        json!({
            "jailed": jailed,
            "setup_ns": setup_ns,
            "turn_ns": turns,
            "other_ns": others,
            "total_ns": total_ns,
            "error_replies": errors,
            "replies_sha256": hex(&digest.finalize()),
            "stats": stats,
            "exit_code": status.code(),
        }),
    );
}
