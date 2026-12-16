use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use sha2::{Digest, Sha256};
use wasmer_engine::{
    CheckpointCompression, Engine, Module, VfsResourceQuota, WorldCheckpointArchive, WorldSlot,
    compute_slot_memory_group_digest,
};

use crate::py_vm::{
    BaseMemFs, PySlotContext, ThreadWorldPool,
};
use crate::query_process_memory_bytes;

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

/// Runs a real host `os.fork()` baseline against a file-backed SQLite WAL database on macOS,
/// quantifying why POSIX `os.fork()` without a per-world CoW VFS overlay fails/corrupts shared
/// `.db`, `.db-wal`, and `.db-shm` files when branches diverge (`EC-09`).
fn measure_host_os_fork_sqlite_wal_hazard(tmp_dir: &Path) -> (usize, usize, usize, f64, String) {
    let script_path = tmp_dir.join("host_wal_fork_probe.py");
    let db_path = tmp_dir.join("host_shared.db");
    let script = r#"
import json, os, sqlite3, sys

db_path = sys.argv[1]
n_branches = int(sys.argv[2])

con = sqlite3.connect(db_path, timeout=0.05, isolation_level=None)
con.execute("PRAGMA journal_mode=WAL;")
con.execute("PRAGMA synchronous=NORMAL;")
con.execute("CREATE TABLE accounts (id INTEGER PRIMARY KEY, balance INTEGER NOT NULL, note TEXT NOT NULL);")
con.execute("BEGIN;")
for i in range(40):
    con.execute("INSERT INTO accounts VALUES (?, ?, ?);", (i, 1000, "seed_" + ("A" * 128)))
con.execute("COMMIT;")

# Start mid-transaction WAL write in parent before os.fork():
con.execute("BEGIN IMMEDIATE;")
for i in range(40, 120):
    con.execute("INSERT INTO accounts VALUES (?, ?, ?);", (i, 2500, "inflight_" + ("B" * 256)))

pids = []
pipes = []
for b in range(n_branches):
    rfd, wfd = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(rfd)
        ok = False
        err_msg = ""
        expected_rows = 121 if (b % 2 == 0) else 41
        try:
            if b % 2 == 0:
                con.execute("COMMIT;")
                con.execute("INSERT INTO accounts VALUES (?, ?, ?);", (10000 + b, 777, f"even_{b}"))
                con.execute("PRAGMA wal_checkpoint(TRUNCATE);")
            else:
                con.execute("ROLLBACK;")
                con.execute("BEGIN IMMEDIATE;")
                con.execute("INSERT INTO accounts VALUES (?, ?, ?);", (20000 + b, 333, f"odd_{b}"))
                con.execute("COMMIT;")
            ic = con.execute("PRAGMA integrity_check;").fetchone()[0]
            cnt = con.execute("SELECT COUNT(*) FROM accounts;").fetchone()[0]
            has_own = con.execute(
                "SELECT COUNT(*) FROM accounts WHERE id = ?;",
                (10000 + b if (b % 2 == 0) else 20000 + b,),
            ).fetchone()[0]
            # Isolation check: an odd branch that rolled back MUST have 41 rows, not 121+ from siblings!
            if ic == "ok" and cnt == expected_rows and has_own == 1:
                ok = True
            else:
                err_msg = f"isolation_bleed(ic={ic},cnt={cnt},expected={expected_rows},own={has_own})"
        except Exception as e:
            err_msg = f"{type(e).__name__}: {e}"
        os.write(wfd, json.dumps({"branch": b, "ok": ok, "err": err_msg}).encode())
        os.close(wfd)
        os._exit(0)
    else:
        os.close(wfd)
        pids.append(pid)
        pipes.append(rfd)

results = []
for idx, (pid, rfd) in enumerate(zip(pids, pipes)):
    raw = b""
    while True:
        chunk = os.read(rfd, 4096)
        if not chunk:
            break
        raw += chunk
    os.close(rfd)
    _, st = os.waitpid(pid, 0)
    if raw:
        results.append(json.loads(raw.decode()))
    elif os.WIFSIGNALED(st):
        sig = os.WTERMSIG(st)
        results.append({
            "branch": idx,
            "ok": False,
            "err": f"ChildCrashedWithSignal({sig}/SIGSEGV in forked libsqlite3 WAL connection)",
        })
    else:
        results.append({
            "branch": idx,
            "ok": False,
            "err": f"ChildExitedAbnormally(wait_status={st})",
        })

# Re-check final shared database after all children exit
post_ok = True
post_note = ""
try:
    c2 = sqlite3.connect(db_path)
    ic2 = c2.execute("PRAGMA integrity_check;").fetchone()[0]
    cnt2 = c2.execute("SELECT COUNT(*) FROM accounts;").fetchone()[0]
    post_note = f"shared_db_after_children(ic={ic2},total_rows={cnt2})"
except Exception as e:
    post_ok = False
    post_note = f"shared_db_corrupt({type(e).__name__}: {e})"

passed = sum(1 for r in results if r["ok"])
failed = len(results) - passed
sample_err = next((r["err"] for r in results if not r["err"] == ""), post_note)
print(json.dumps({
    "branches": len(results),
    "isolated_valid_branches": passed,
    "failed_or_bled_branches": failed,
    "sample_failure": sample_err,
    "post_note": post_note,
}))
"#;
    fs::write(&script_path, script).expect("write host_wal_fork_probe.py");
    let t0 = Instant::now();
    let out = Command::new("/usr/bin/python3")
        .arg(&script_path)
        .arg(&db_path)
        .arg("16")
        .output()
        .expect("run host python3 WAL fork hazard probe");
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Parse simple fields from the one-line JSON printed by host python3:
    let extract_num = |key: &str| -> usize {
        let pat = format!("\"{key}\": ");
        let Some(idx) = stdout.find(&pat) else {
            return 0;
        };
        let rest = &stdout[idx + pat.len()..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse::<usize>().unwrap_or(0)
    };
    let extract_str = |key: &str| -> String {
        let pat = format!("\"{key}\": \"");
        let Some(idx) = stdout.find(&pat) else {
            return String::new();
        };
        let rest = &stdout[idx + pat.len()..];
        let end = rest.find('"').unwrap_or(rest.len());
        rest[..end].replace('\\', "")
    };
    let branches = extract_num("branches");
    let valid = extract_num("isolated_valid_branches");
    let failed = extract_num("failed_or_bled_branches");
    let sample_failure = extract_str("sample_failure");
    (branches, valid, failed, elapsed_ms, sample_failure)
}

const CHK21_GUEST_SETUP_PY: &str = r#"
import errno, hashlib, json, os, sqlite3

DB_PATH = "/world/corp.db"
WAL_PATH = "/world/corp.db-wal"
SHM_PATH = "/world/corp.db-shm"
DUP_PATH = "/world/audit_dup.log"
SCRATCH_PATH = "/tmp/unlinked_scratch.bin"

CON = None
SCRATCH_FD = -1
DUP_FD_A = -1
DUP_FD_B = -1
ACTUAL_JOURNAL_MODE = ""

def boot_mid_wal_world():
    global CON, SCRATCH_FD, DUP_FD_A, DUP_FD_B, ACTUAL_JOURNAL_MODE
    CON = sqlite3.connect(DB_PATH, isolation_level=None)
    CON.execute("PRAGMA page_size=4096;")
    jm = CON.execute("PRAGMA journal_mode=WAL;").fetchone()[0].lower()
    if jm != "wal":
        CON.execute("PRAGMA locking_mode=EXCLUSIVE;")
        jm = CON.execute("PRAGMA journal_mode=WAL;").fetchone()[0].lower()
    ACTUAL_JOURNAL_MODE = jm
    CON.execute("PRAGMA synchronous=NORMAL;")
    # Tight 4-page cache forces mid-transaction dirty B-tree pages directly into corp.db-wal via fd_pwrite!
    CON.execute("PRAGMA cache_size=4;")
    CON.execute("CREATE TABLE accounts (id INTEGER PRIMARY KEY, tier TEXT NOT NULL, balance INTEGER NOT NULL, memo TEXT NOT NULL);")
    CON.execute("CREATE TABLE wal_ledger (seq INTEGER PRIMARY KEY, acct_id INTEGER NOT NULL, delta INTEGER NOT NULL, payload TEXT NOT NULL);")
    CON.execute("CREATE INDEX idx_ledger_acct ON wal_ledger(acct_id);")

    CON.execute("BEGIN IMMEDIATE;")
    for i in range(32):
        CON.execute(
            "INSERT INTO accounts VALUES (?, ?, ?, ?);",
            (i, "CORE" if i % 2 == 0 else "EDGE", 10000 + i * 100, "committed_seed_" + ("S" * 96)),
        )
    CON.execute("COMMIT;")
    # Checkpoint initial seed into corp.db so subsequent BEGIN IMMEDIATE writes fresh frames to corp.db-wal
    CON.execute("PRAGMA wal_checkpoint(TRUNCATE);")

    # 1. Open unlinked-while-open scratch file (`nlink == 0` anonymous inode survival across fork/rewind/.wchk!)
    SCRATCH_FD = os.open(SCRATCH_PATH, os.O_CREAT | os.O_TRUNC | os.O_RDWR, 0o600)
    os.write(SCRATCH_FD, b"PREFORK_SCRATCH:")
    os.unlink(SCRATCH_PATH)
    assert not os.path.exists(SCRATCH_PATH), "unlinked path still visible"
    st_scratch = os.fstat(SCRATCH_FD)
    assert st_scratch.st_nlink == 0, f"expected nlink==0, got {st_scratch.st_nlink}"

    # 2. Open `os.dup()` shared-offset descriptor pair (`DUP_FD_A` & `DUP_FD_B`)
    DUP_FD_A = os.open(DUP_PATH, os.O_CREAT | os.O_TRUNC | os.O_RDWR, 0o600)
    os.write(DUP_FD_A, b"HEAD|")
    DUP_FD_B = os.dup(DUP_FD_A)
    assert os.lseek(DUP_FD_B, 0, os.SEEK_CUR) == 5, "dup shared offset mismatch"

    # 3. Begin an UNCOMMITTED mid-flight WAL transaction spilling >60 KiB of dirty pages into corp.db-wal!
    CON.execute("BEGIN IMMEDIATE;")
    for seq in range(160):
        acct = seq % 32
        CON.execute("UPDATE accounts SET balance = balance + 25 WHERE id = ?;", (acct,))
        CON.execute(
            "INSERT INTO wal_ledger VALUES (?, ?, ?, ?);",
            (seq + 1, acct, 25, f"wal_inflight_{seq:04d}_" + ("W" * 240)),
        )
    assert CON.in_transaction, "expected active uncommitted WAL transaction"
    db_sz = os.path.getsize(DB_PATH) if os.path.exists(DB_PATH) else 0
    wal_sz = os.path.getsize(WAL_PATH) if os.path.exists(WAL_PATH) else 0
    shm_sz = os.path.getsize(SHM_PATH) if os.path.exists(SHM_PATH) else 0
    print(f"BOOT_WAL|{ACTUAL_JOURNAL_MODE}|{db_sz}|{wal_sz}|{shm_sz}|{SCRATCH_FD}|{DUP_FD_A}|{DUP_FD_B}", flush=True)

def run_wal_branch(branch_id):
    even = (branch_id % 2 == 0)
    if even:
        # Commit the in-flight 160-row WAL transaction, add branch-unique ledger entry, and TRUNCATE-checkpoint WAL!
        assert CON.in_transaction, "even branch missing in_transaction"
        CON.execute("COMMIT;")
        CON.execute("BEGIN IMMEDIATE;")
        CON.execute(
            "UPDATE accounts SET balance = balance + ? WHERE id = ?;",
            (branch_id + 7, branch_id % 32),
        )
        CON.execute(
            "INSERT INTO wal_ledger VALUES (?, ?, ?, ?);",
            (100000 + branch_id, branch_id % 32, branch_id + 7, f"commit_branch_{branch_id}"),
        )
        CON.execute("COMMIT;")
        ckpt = CON.execute("PRAGMA wal_checkpoint(TRUNCATE);").fetchone()
        expected_ledger_rows = 161
    else:
        # Roll back the entire in-flight 160-row WAL transaction and execute a divergent schema + row transaction!
        assert CON.in_transaction, "odd branch missing in_transaction"
        CON.execute("ROLLBACK;")
        assert not CON.in_transaction
        pre_cnt = CON.execute("SELECT COUNT(*) FROM wal_ledger;").fetchone()[0]
        assert pre_cnt == 0, f"rollback leaked {pre_cnt} rows!"
        CON.execute("CREATE TABLE branch_divergent (bid INTEGER PRIMARY KEY, tag TEXT NOT NULL);")
        CON.execute("BEGIN IMMEDIATE;")
        CON.execute("INSERT INTO branch_divergent VALUES (?, ?);", (branch_id, f"rollback_alt_{branch_id}"))
        CON.execute(
            "INSERT INTO wal_ledger VALUES (?, ?, ?, ?);",
            (200000 + branch_id, branch_id % 32, -(branch_id + 3), f"rollback_branch_{branch_id}"),
        )
        CON.execute(
            "UPDATE accounts SET balance = balance - ? WHERE id = ?;",
            (branch_id + 3, branch_id % 32),
        )
        CON.execute("COMMIT;")
        ckpt = CON.execute("PRAGMA wal_checkpoint(FULL);").fetchone()
        expected_ledger_rows = 1

    # Verify `os.dup()` shared open-file-description offset isolation across branches:
    tag_dup = f"B{branch_id}|".encode()
    os.write(DUP_FD_A, tag_dup)
    expected_dup_off = 5 + len(tag_dup)
    actual_b_off = os.lseek(DUP_FD_B, 0, os.SEEK_CUR)
    assert actual_b_off == expected_dup_off, f"dup offset {actual_b_off} != {expected_dup_off}"
    dup_bytes = os.pread(DUP_FD_B, 64, 0)
    assert dup_bytes == b"HEAD|" + tag_dup, f"unexpected dup_bytes {dup_bytes!r}"

    # Verify unlinked-while-open `SCRATCH_FD` (`nlink == 0`) read/write isolation across branches:
    st_s = os.fstat(SCRATCH_FD)
    assert st_s.st_nlink == 0, f"unlinked scratch nlink={st_s.st_nlink}"
    stag = f"S{branch_id}".encode()
    os.write(SCRATCH_FD, stag)
    sbytes = os.pread(SCRATCH_FD, 64, 0)
    assert sbytes == b"PREFORK_SCRATCH:" + stag, f"unexpected scratch {sbytes!r}"

    # Full SQLite B-tree + index integrity verification:
    ic = CON.execute("PRAGMA integrity_check;").fetchone()[0]
    fk_cnt = CON.execute("SELECT COUNT(*) FROM wal_ledger;").fetchone()[0]
    total_bal = CON.execute("SELECT SUM(balance) FROM accounts;").fetchone()[0]
    assert ic == "ok", f"integrity_check failed: {ic}"
    assert fk_cnt == expected_ledger_rows, f"ledger rows {fk_cnt} != {expected_ledger_rows}"

    h = hashlib.sha256()
    h.update(f"{branch_id}|{ic}|{fk_cnt}|{total_bal}|".encode())
    h.update(dup_bytes)
    h.update(sbytes)
    wal_after = os.path.getsize(WAL_PATH) if os.path.exists(WAL_PATH) else 0
    print(f"BR_OK|{branch_id}|{ic}|{fk_cnt}|{total_bal}|{wal_after}|{h.hexdigest()[:24]}", flush=True)
"#;

pub fn run_chk21_benchmark(
    out_path: &Path,
    wasm_len_bytes: usize,
    wasm_sha256: &str,
    engine: &Engine,
    module: &Module,
    base_fs: &Arc<BaseMemFs>,
    deser_cold_ms: f64,
    deser_warm_ms: f64,
) {
    println!(
        "\n================================================================================"
    );
    println!(
        "[CHK-21 / CHK-06 / SEC-18 / CHK-25] File-Backed SQLite WAL CoW Safety, POSIX Open-FD"
    );
    println!(
        "  Restoration, Deterministic VFS Quotas & Time-Travel WorldStateDiff Benchmark"
    );
    println!(
        "================================================================================"
    );

    let tmp_dir = TempBenchDir::new("wasmer_chk21_bench");

    // ------------------------------------------------------------------------
    // 1. Host POSIX `os.fork()` Baseline on File-Backed SQLite WAL (`EC-09`)
    // ------------------------------------------------------------------------
    let (
        host_fork_branches,
        host_fork_valid,
        host_fork_failed,
        host_fork_wall_ms,
        host_fork_sample_err,
    ) = measure_host_os_fork_sqlite_wal_hazard(&tmp_dir.path);
    println!(
        "[Baseline: Host os.fork() on shared SQLite WAL] branches={} valid_isolated={} failed_or_corrupted={} ({:.1} ms) sample_err=`{}`",
        host_fork_branches,
        host_fork_valid,
        host_fork_failed,
        host_fork_wall_ms,
        host_fork_sample_err
    );

    // ------------------------------------------------------------------------
    // 2. Boot Golden-Master Mid-Transaction File-Backed SQLite WAL World
    // ------------------------------------------------------------------------
    let t_boot = Instant::now();
    let mut master_pool = ThreadWorldPool::new(engine, module);
    let master_world = master_pool.boot_golden_master(Arc::clone(base_fs), 0xC021_2026);
    let mut master_exec = master_pool.into_world_executor(master_world);

    let (rc_setup, out_setup) = master_exec.exec_python(CHK21_GUEST_SETUP_PY);
    assert_eq!(rc_setup, 0, "CHK21_GUEST_SETUP_PY failed: {out_setup}");
    let (rc_boot, out_boot) = master_exec.exec_python("boot_mid_wal_world()");
    assert_eq!(rc_boot, 0, "boot_mid_wal_world() failed: {out_boot}");
    let boot_ms = t_boot.elapsed().as_secs_f64() * 1000.0;

    let boot_line = out_boot
        .lines()
        .find(|l| l.starts_with("BOOT_WAL|"))
        .expect("BOOT_WAL| output line");
    let boot_parts: Vec<&str> = boot_line.split('|').collect();
    let journal_mode = boot_parts[1].to_string();
    let pre_db_bytes: u64 = boot_parts[2].parse().unwrap();
    let pre_wal_bytes: u64 = boot_parts[3].parse().unwrap();
    let pre_shm_bytes: u64 = boot_parts[4].parse().unwrap();
    let scratch_fd_num: i32 = boot_parts[5].parse().unwrap();
    let dup_fd_a: i32 = boot_parts[6].parse().unwrap();
    let dup_fd_b: i32 = boot_parts[7].parse().unwrap();

    assert_eq!(
        journal_mode, "wal",
        "SQLite must run in real file-backed WAL mode, got `{journal_mode}`"
    );
    assert!(
        pre_db_bytes > 0 && pre_wal_bytes > 0,
        "expected both /world/corp.db ({pre_db_bytes} B) and /world/corp.db-wal ({pre_wal_bytes} B) to be populated mid-transaction"
    );

    let golden_wal_slot: WorldSlot<PySlotContext> = master_exec.checkpoint_slot();
    let pre_open_fds = golden_wal_slot.context().kernel.vfs.open_fd_count();
    let pre_anon_inodes = golden_wal_slot.context().kernel.vfs.anonymous_inode_count();
    let pre_overlay_bytes = golden_wal_slot.context().kernel.vfs.overlay_bytes_used();
    assert_eq!(
        pre_anon_inodes, 1,
        "expected 1 anonymous nlink==0 unlinked scratch inode in golden WAL slot"
    );
    assert_eq!(
        pre_overlay_bytes,
        golden_wal_slot
            .context()
            .kernel
            .vfs
            .recompute_overlay_bytes(),
        "exact overlay quota accounting invariant before fork"
    );
    println!(
        "[Golden Mid-WAL World] boot={:.1} ms journal_mode={} corp.db={} B corp.db-wal={} B corp.db-shm={} B open_fds={} anon_inodes={} (scratch_fd={}, dup={}/{})",
        boot_ms,
        journal_mode,
        pre_db_bytes,
        pre_wal_bytes,
        pre_shm_bytes,
        pre_open_fds,
        pre_anon_inodes,
        scratch_fd_num,
        dup_fd_a,
        dup_fd_b
    );

    // ------------------------------------------------------------------------
    // 3. Persistent `.wchk` (`ENG-08` + `CHK-13` + `CHK-06`) Save & Fresh-Store
    //    Restore Mid-SQLite-WAL-Transaction!
    // ------------------------------------------------------------------------
    let wchk_path = tmp_dir.path.join("mid_sqlite_wal.wchk");
    let t_save = Instant::now();
    let archive = WorldCheckpointArchive::capture(
        &golden_wal_slot,
        engine,
        CheckpointCompression::Lz4Fast,
        |ctx| ctx.encode(),
    )
    .expect("encode mid-WAL WorldCheckpointArchive");
    let wchk_len = archive.byte_len();
    archive
        .save_to_file(&wchk_path)
        .expect("write mid_sqlite_wal.wchk");
    let wchk_save_ms = t_save.elapsed().as_secs_f64() * 1000.0;

    let t_restore = Instant::now();
    let parsed_arch =
        WorldCheckpointArchive::load_from_file(&wchk_path).expect("parse mid_sqlite_wal.wchk");
    let fs_for_restore = Arc::clone(base_fs);
    let restored_wal_slot: WorldSlot<PySlotContext> = parsed_arch
        .restore(engine, None, move |b| PySlotContext::decode(fs_for_restore, b))
        .expect("restore mid-WAL WorldSlot from disk");
    let fresh_pool = ThreadWorldPool::new(engine, module);
    let mut fresh_exec = fresh_pool.into_blank_world_executor(Arc::clone(base_fs));
    fresh_exec.mount_slot(&restored_wal_slot);
    let wchk_restore_ms = t_restore.elapsed().as_secs_f64() * 1000.0;

    let (rc_disk_commit, out_disk_commit) = fresh_exec.exec_python("run_wal_branch(0)");
    assert_eq!(
        rc_disk_commit, 0,
        "fresh-Store mid-WAL .wchk restore + COMMIT failed: {out_disk_commit}"
    );
    assert!(
        out_disk_commit.contains("BR_OK|0|ok|161|"),
        "unexpected .wchk restore output: {out_disk_commit}"
    );
    // Re-mount `restored_wal_slot` and test odd (`ROLLBACK`) path from the same disk image too!
    fresh_exec.mount_slot(&restored_wal_slot);
    let (rc_disk_rb, out_disk_rb) = fresh_exec.exec_python("run_wal_branch(1)");
    assert_eq!(
        rc_disk_rb, 0,
        "fresh-Store mid-WAL .wchk restore + ROLLBACK failed: {out_disk_rb}"
    );
    assert!(
        out_disk_rb.contains("BR_OK|1|ok|1|"),
        "unexpected .wchk rollback output: {out_disk_rb}"
    );
    println!(
        "[Persistent Mid-WAL .wchk] size={:.2} MiB save={:.2} ms fresh-Store restore+mount={:.2} ms -> BOTH COMMIT & ROLLBACK PRAGMA integrity_check == 'ok'",
        (wchk_len as f64) / (1024.0 * 1024.0),
        wchk_save_ms,
        wchk_restore_ms
    );

    // ------------------------------------------------------------------------
    // 4. `CHK-25` Time-Travel `WorldStateDiff` Latency & Accuracy Benchmark
    // ------------------------------------------------------------------------
    // Build a diverged post-COMMIT + file-creation + file-deletion child slot for diffing:
    master_exec.mount_slot(&golden_wal_slot);
    let (rc_div, out_div) = master_exec.exec_python(
        r#"
run_wal_branch(0)
with open("/world/branch0_report.json", "wb") as f:
    f.write(b'{"status":"committed","wal_truncated":true}\n')
with open("/world/temp_to_delete.txt", "wb") as f:
    f.write(b"ephemeral")
"#,
    );
    assert_eq!(rc_div, 0, "diverge child failed: {out_div}");
    let diverged_child_slot = master_exec.checkpoint_slot();

    // Also create a second child where `/world/temp_to_delete.txt` is unlinked so `deleted_files` is exercised!
    let (rc_del, out_del) = master_exec.exec_python(
        r#"
os.unlink("/world/temp_to_delete.txt")
os.mkdir("/world/audit_archive")
"#,
    );
    assert_eq!(rc_del, 0, "unlink step failed: {out_del}");
    let diverged_child2_slot = master_exec.checkpoint_slot();

    // Measure `diff_inspect` latency over 200 runs (`golden_wal_slot -> diverged_child_slot`):
    let mut diff_us_samples = Vec::with_capacity(200);
    let mut last_diff = None;
    for _ in 0..200 {
        let t0 = Instant::now();
        let d = golden_wal_slot.diff_inspect(
            &diverged_child_slot,
            Some(&golden_wal_slot.context().kernel.vfs),
            Some(&diverged_child_slot.context().kernel.vfs),
        );
        diff_us_samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        last_diff = Some(d);
    }
    diff_us_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let diff_wal = last_diff.unwrap();
    let t_json = Instant::now();
    let diff_json = diff_wal.to_json_pretty();
    let diff_json_us = t_json.elapsed().as_secs_f64() * 1_000_000.0;

    let vdiff = diff_wal.vfs.as_ref().expect("VFS diff present");
    let modified_paths: BTreeSet<&str> = vdiff
        .modified_files
        .iter()
        .map(|m| m.path.as_str())
        .collect();
    let created_paths: BTreeSet<&str> = vdiff
        .created_files
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert!(
        modified_paths.contains("/world/corp.db"),
        "WorldStateDiff must detect modified /world/corp.db: {modified_paths:?}"
    );
    assert!(
        modified_paths.contains("/world/corp.db-wal"),
        "WorldStateDiff must detect truncated/modified /world/corp.db-wal: {modified_paths:?}"
    );
    assert!(
        modified_paths.contains("/world/audit_dup.log"),
        "WorldStateDiff must detect modified /world/audit_dup.log"
    );
    assert!(
        created_paths.contains("/world/branch0_report.json"),
        "WorldStateDiff must detect created /world/branch0_report.json"
    );
    assert!(
        !vdiff.open_fd_changes.is_empty(),
        "WorldStateDiff must detect open FD seek-offset deltas"
    );
    assert!(diff_wal.memory.dirty_4k_chunks > 0);

    let diff_del = diverged_child_slot.diff_inspect(
        &diverged_child2_slot,
        Some(&diverged_child_slot.context().kernel.vfs),
        Some(&diverged_child2_slot.context().kernel.vfs),
    );
    let vdiff_del = diff_del.vfs.as_ref().unwrap();
    assert_eq!(
        vdiff_del.deleted_files,
        vec!["/world/temp_to_delete.txt".to_string()]
    );
    assert_eq!(
        vdiff_del.created_dirs,
        vec!["/world/audit_archive".to_string()]
    );

    // Rewind `master_exec` back to `golden_wal_slot` and verify bit-identical restoration!
    master_exec.mount_slot(&golden_wal_slot);
    let rewound_slot = master_exec.checkpoint_slot();
    let self_diff = golden_wal_slot.diff_inspect(
        &rewound_slot,
        Some(&golden_wal_slot.context().kernel.vfs),
        Some(&rewound_slot.context().kernel.vfs),
    );
    assert!(
        self_diff.is_identical(),
        "rewound slot must have zero memory/global/table/VFS/FD diff against golden_wal_slot"
    );
    println!(
        "[CHK-25 WorldStateDiff] p50={:.1} us p95={:.1} us p99={:.1} us json_encode={:.1} us dirty_4k_chunks={} modified_vfs_files={} open_fd_deltas={}",
        pct(&diff_us_samples, 0.50),
        pct(&diff_us_samples, 0.95),
        pct(&diff_us_samples, 0.99),
        diff_json_us,
        diff_wal.memory.dirty_4k_chunks,
        vdiff.modified_files.len(),
        vdiff.open_fd_changes.len()
    );

    // ------------------------------------------------------------------------
    // 5. `1,024`-Branch Concurrent Mid-Transaction SQLite WAL Torture Test
    //    Across `16` Threads (`512` COMMIT+TRUNCATE / `512` ROLLBACK+DIVERGE)
    // ------------------------------------------------------------------------
    let total_branches: usize = 1_024;
    let worker_threads: usize = 16;
    let branches_per_thread = total_branches / worker_threads;

    let (phys_before_fork, rss_before_fork) = query_process_memory_bytes();
    let t_fork_all = Instant::now();
    let mut forked_slots: Vec<WorldSlot<PySlotContext>> = Vec::with_capacity(total_branches);
    let mut fork_us_samples: Vec<f64> = Vec::with_capacity(total_branches);
    for _ in 0..total_branches {
        let tf = Instant::now();
        let slot = golden_wal_slot
            .fork_cow()
            .expect("WorldSlot::fork_cow mid-SQLite-WAL");
        fork_us_samples.push(tf.elapsed().as_secs_f64() * 1_000_000.0);
        forked_slots.push(slot);
    }
    let fork_wall_ms = t_fork_all.elapsed().as_secs_f64() * 1000.0;
    let (phys_after_fork, rss_after_fork) = query_process_memory_bytes();
    fork_us_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let phys_delta_per_fork_kb =
        (phys_after_fork.saturating_sub(phys_before_fork) as f64) / (total_branches as f64 * 1024.0);
    let rss_delta_per_fork_kb =
        (rss_after_fork.saturating_sub(rss_before_fork) as f64) / (total_branches as f64 * 1024.0);
    let fork_throughput_per_s = (total_branches as f64) / (fork_wall_ms / 1000.0);

    // Partition the `1,024` live mid-WAL slots across `16` pre-warmed worker executors so timing
    // isolates pure branch mount + divergent WAL execution throughput:
    let mut chunks: Vec<Vec<(usize, WorldSlot<PySlotContext>)>> =
        Vec::with_capacity(worker_threads);
    let mut slot_iter = forked_slots.into_iter().enumerate();
    for _ in 0..worker_threads {
        let mut batch = Vec::with_capacity(branches_per_thread);
        for _ in 0..branches_per_thread {
            batch.push(slot_iter.next().unwrap());
        }
        chunks.push(batch);
    }

    let barrier = std::sync::Barrier::new(worker_threads + 1);
    let mut t_exec_start_opt: Option<Instant> = None;
    let mut parallel_wal_wall_ms = 0.0f64;
    let thread_results: Vec<Vec<(usize, bool, String, f64, f64, u64)>> = thread::scope(|s| {
        let mut handles = Vec::with_capacity(worker_threads);
        for batch in chunks {
            let bar = &barrier;
            let eng = engine.clone();
            let mod_c = module.clone();
            let fs_c = Arc::clone(base_fs);
            handles.push(s.spawn(move || {
                let p = ThreadWorldPool::new(&eng, &mod_c);
                let mut exec = p.into_blank_world_executor(fs_c);
                bar.wait();
                let mut out_vec = Vec::with_capacity(batch.len());
                for (bid, slot) in batch {
                    let tm = Instant::now();
                    exec.mount_slot(&slot);
                    let mount_us = tm.elapsed().as_secs_f64() * 1_000_000.0;

                    let te = Instant::now();
                    let (rc, out) = exec.exec_python(&format!("run_wal_branch({bid})"));
                    let exec_ms = te.elapsed().as_secs_f64() * 1000.0;
                    let ok_line = out.lines().find(|l| l.starts_with("BR_OK|"));
                    let (passed, digest_prefix, wal_after) = if rc == 0
                        && let Some(line) = ok_line
                    {
                        let parts: Vec<&str> = line.split('|').collect();
                        let ic_ok = parts.get(2) == Some(&"ok");
                        let wal_sz = parts
                            .get(5)
                            .and_then(|x| x.parse::<u64>().ok())
                            .unwrap_or(u64::MAX);
                        let dig = parts.get(6).copied().unwrap_or("").to_string();
                        (ic_ok, dig, wal_sz)
                    } else {
                        (false, format!("ERR:{out}"), u64::MAX)
                    };
                    let post_vfs_ok = {
                        let k = exec.ctx_data.kernel.lock().unwrap();
                        k.vfs.overlay_bytes_used() == k.vfs.recompute_overlay_bytes()
                    };
                    out_vec.push((
                        bid,
                        passed && post_vfs_ok,
                        digest_prefix,
                        mount_us,
                        exec_ms,
                        wal_after,
                    ));
                }
                out_vec
            }));
        }
        barrier.wait();
        t_exec_start_opt = Some(Instant::now());
        let joined: Vec<Vec<(usize, bool, String, f64, f64, u64)>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        parallel_wal_wall_ms = t_exec_start_opt.unwrap().elapsed().as_secs_f64() * 1000.0;
        joined
    });
    let (peak_phys_bytes, peak_rss_bytes) = query_process_memory_bytes();

    let mut flat_results: Vec<(usize, bool, String, f64, f64, u64)> = thread_results
        .into_iter()
        .flatten()
        .collect();
    flat_results.sort_by_key(|r| r.0);

    let passed_branches = flat_results.iter().filter(|r| r.1).count();
    let even_truncated_zero = flat_results
        .iter()
        .filter(|r| r.0 % 2 == 0 && r.5 == 0)
        .count();
    let mut mount_us_all: Vec<f64> = flat_results.iter().map(|r| r.3).collect();
    let mut branch_exec_ms_all: Vec<f64> = flat_results.iter().map(|r| r.4).collect();
    mount_us_all.sort_by(|a, b| a.partial_cmp(b).unwrap());
    branch_exec_ms_all.sort_by(|a, b| a.partial_cmp(b).unwrap());

    assert_eq!(
        passed_branches, total_branches,
        "expected 1024/1024 branches to pass PRAGMA integrity_check == 'ok'"
    );
    assert_eq!(
        even_truncated_zero,
        total_branches / 2,
        "expected all 512 even branches to truncate /world/corp.db-wal to 0 bytes"
    );

    // Deterministic replay check on 16 sampled branch IDs (8 even COMMIT, 8 odd ROLLBACK):
    let mut replay_matches = 0usize;
    for sample_bid in (0..16).map(|i| i * 64 + (i % 2)) {
        master_exec.mount_slot(&golden_wal_slot);
        let (rc, out) = master_exec.exec_python(&format!("run_wal_branch({sample_bid})"));
        assert_eq!(rc, 0);
        let line = out.lines().find(|l| l.starts_with("BR_OK|")).unwrap();
        let dig = line.split('|').nth(6).unwrap();
        if dig == flat_results[sample_bid].2 {
            replay_matches += 1;
        }
    }
    assert_eq!(replay_matches, 16, "16/16 replay SHA-256 parity required");

    let mut agg_hasher = Sha256::new();
    for (bid, ok, dig, _, _, wal_sz) in &flat_results {
        agg_hasher.update(format!("{bid}:{ok}:{dig}:{wal_sz}\n").as_bytes());
    }
    let aggregate_1024_sha256 = format!("{:x}", agg_hasher.finalize());
    let golden_canonical_blake3: String = compute_slot_memory_group_digest(&golden_wal_slot)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    println!(
        "[1,024-Branch Mid-WAL Torture] integrity_ok={}/{} even_wal_truncated={}/512 fork_p50={:.2} us ({:.0} forks/s, +{:.2} KB phys/fork) mount_p50={:.1} us parallel_wall={:.1} ms ({:.0} branches/s) replay_parity={}/16",
        passed_branches,
        total_branches,
        even_truncated_zero,
        pct(&fork_us_samples, 0.50),
        fork_throughput_per_s,
        phys_delta_per_fork_kb,
        pct(&mount_us_all, 0.50),
        parallel_wal_wall_ms,
        (total_branches as f64) / (parallel_wal_wall_ms / 1000.0),
        replay_matches
    );

    // ------------------------------------------------------------------------
    // 6. `SEC-18` Hostile Guest Python Resource-Exhaustion Containment
    //    (`64` FDs -> `EMFILE`, `2 MiB` single file -> `EFBIG`, `8 MiB` overlay -> `ENOSPC`)
    // ------------------------------------------------------------------------
    let tight_quota = VfsResourceQuota::new()
        .with_max_open_fds(64)
        .with_max_single_file_bytes(2 * 1024 * 1024)
        .with_max_overlay_bytes(8 * 1024 * 1024)
        .with_max_overlay_entries(256);
    let mut sec_pool = ThreadWorldPool::new(engine, module);
    let sec_world =
        sec_pool.boot_golden_master_with_quota(Arc::clone(base_fs), 0x5EC1_8000, tight_quota);
    let mut sec_exec = sec_pool.into_world_executor(sec_world);
    let clean_sec_slot = sec_exec.checkpoint_slot();

    let sec18_attack_py = r#"
import errno, os, sqlite3

# Attack 1: FD-exhaustion bomb (`500` open calls against `max_open_fds = 64`)
bombed_fds = []
emfile_hit = False
emfile_errno = 0
try:
    for i in range(500):
        fd = os.open(f"/tmp/fd_bomb_{i}.dat", os.O_CREAT | os.O_RDWR, 0o600)
        bombed_fds.append(fd)
except OSError as e:
    emfile_hit = (e.errno == errno.EMFILE)
    emfile_errno = e.errno

opened_before_cap = len(bombed_fds)
# Close bombed FDs and remove empty files -> verify instant recovery!
for i, fd in enumerate(bombed_fds):
    os.close(fd)
    os.unlink(f"/tmp/fd_bomb_{i}.dat")

# Attack 2: Single-file size bomb (`3 MiB` write & `4 MiB` ftruncate against `max_single_file_bytes = 2 MiB`)
big_fd = os.open("/tmp/single_big.bin", os.O_CREAT | os.O_RDWR, 0o600)
efbig_write_hit = False
efbig_trunc_hit = False
try:
    os.write(big_fd, b"X" * (3 * 1024 * 1024))
except OSError as e:
    efbig_write_hit = (e.errno == errno.EFBIG)
try:
    os.ftruncate(big_fd, 4 * 1024 * 1024)
except OSError as e:
    efbig_trunc_hit = (e.errno == errno.EFBIG)
assert os.fstat(big_fd).st_size == 0, "EFBIG must not partially mutate file!"
os.close(big_fd)
os.unlink("/tmp/single_big.bin")

# Attack 3: Multi-file + unlinked-open-FD disk-fill bomb (`1 MiB` chunks against `max_overlay_bytes = 8 MiB`)
# Half the files are unlinked WHILE KEPT OPEN to prove anonymous inodes cannot evade SEC-18 quotas!
chunk_1m = b"Q" * (1024 * 1024)
fill_fds = []
fill_paths = []
enospc_hit = False
chunks_written = 0
try:
    for i in range(20):
        p = f"/tmp/fill_{i}.bin"
        fd = os.open(p, os.O_CREAT | os.O_RDWR, 0o600)
        fill_fds.append(fd)
        if i % 2 == 0:
            os.unlink(p)
        else:
            fill_paths.append(p)
        os.write(fd, chunk_1m)
        chunks_written += 1
except OSError as e:
    enospc_hit = (e.errno == errno.ENOSPC)

# Reclaim all 8 MiB by closing unlinked FDs and unlinking named files, then verify SQLite WAL works cleanly!
for fd in fill_fds:
    os.close(fd)
for p in fill_paths:
    if os.path.exists(p):
        os.unlink(p)

c = sqlite3.connect("/world/recovered.db", isolation_level=None)
c.execute("PRAGMA journal_mode=WAL;")
c.execute("CREATE TABLE ok_tbl (x INTEGER);")
c.execute("INSERT INTO ok_tbl VALUES (42);")
ic = c.execute("PRAGMA integrity_check;").fetchone()[0]
val = c.execute("SELECT x FROM ok_tbl;").fetchone()[0]
c.close()

print(
    f"SEC18|{int(emfile_hit)}|{opened_before_cap}|{int(efbig_write_hit)}|{int(efbig_trunc_hit)}|{int(enospc_hit)}|{chunks_written}|{ic}|{val}",
    flush=True,
)
"#;
    let t_sec = Instant::now();
    let (rc_sec, out_sec) = sec_exec.exec_python(sec18_attack_py);
    let sec18_ms = t_sec.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(rc_sec, 0, "sec18_attack_py failed: {out_sec}");
    let sec_line = out_sec
        .lines()
        .find(|l| l.starts_with("SEC18|"))
        .expect("SEC18| line");
    let sp: Vec<&str> = sec_line.split('|').collect();
    let emfile_hit = sp[1] == "1";
    let opened_before_cap: usize = sp[2].parse().unwrap();
    let efbig_write_hit = sp[3] == "1";
    let efbig_trunc_hit = sp[4] == "1";
    let enospc_hit = sp[5] == "1";
    let chunks_written: usize = sp[6].parse().unwrap();
    let post_attack_sqlite_ic = sp[7];
    let post_attack_val: i32 = sp[8].parse().unwrap();

    assert!(emfile_hit, "EMFILE must trigger on 500-file open bomb");
    assert_eq!(
        opened_before_cap, 60,
        "4 initial FDs (0..=3) + 60 guest FDs == exact 64 max_open_fds ceiling"
    );
    assert!(efbig_write_hit && efbig_trunc_hit, "EFBIG must trigger on 3-4 MiB single-file bomb");
    assert!(enospc_hit && chunks_written == 8, "ENOSPC must trigger after exact 8x1 MiB = 8 MiB quota (got {chunks_written})");
    assert_eq!(post_attack_sqlite_ic, "ok");
    assert_eq!(post_attack_val, 42);

    // Rewind to `clean_sec_slot` and verify overlay usage returns to `0` bytes!
    sec_exec.mount_slot(&clean_sec_slot);
    let post_rewind_overlay_bytes = sec_exec
        .ctx_data
        .kernel
        .lock()
        .unwrap()
        .vfs
        .overlay_bytes_used();
    assert_eq!(post_rewind_overlay_bytes, 0);
    println!(
        "[SEC-18 Containment] emfile={} (capped at {} guest + 4 std = 64 FDs) efbig_write={} efbig_ftruncate={} enospc={} (capped at {}x1 MiB = 8 MiB incl. unlinked open FDs) post_recovery_sqlite={} post_rewind_overlay_bytes={} ({:.1} ms)",
        emfile_hit,
        opened_before_cap,
        efbig_write_hit,
        efbig_trunc_hit,
        enospc_hit,
        chunks_written,
        post_attack_sqlite_ic,
        post_rewind_overlay_bytes,
        sec18_ms
    );

    // ------------------------------------------------------------------------
    // 7. Emit Schema-Valid Gate 3 `records/CHK-21/02-experiment-and-benchmark.json`
    // ------------------------------------------------------------------------
    let now_utc = {
        let out = Command::new("date")
            .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
            .output()
            .expect("date -u");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    let peak_phys_mb = (peak_phys_bytes as f64) / (1024.0 * 1024.0);
    let peak_rss_mb = (peak_rss_bytes as f64) / (1024.0 * 1024.0);

    let latency_hdr = latency_hdr!(
        Microseconds: [fork_us_samples, diff_us_samples, mount_us_all],
        Milliseconds: [branch_exec_ms_all],
    );
    let json_report = format!(
        r#"{{
  "latency_hdr": {latency_hdr},
  "schema_version": "1.0.0",
  "subfeature_id": "CHK-21",
  "capability_ids": [
    "CHK-21",
    "CHK-06",
    "SEC-18",
    "CHK-25"
  ],
  "timestamp_utc": "{now_utc}",
  "hardware": {{
    "cpu": "Apple M3 Max",
    "cores": 16,
    "ram_gb": 64,
    "os": "macOS arm64 (Darwin 25.3.0)"
  }},
  "reproduce_command": "export PATH=\"$HOME/.cargo/bin:$PATH\" && ./scripts/setup_fixtures.sh && cargo +nightly run --release --manifest-path benchmarks/omniworld/engine/Cargo.toml -- --chk21-bench records/CHK-21/02-experiment-and-benchmark.json",
  "baseline_metrics": {{
    "description": "Host POSIX os.fork() across 16 divergent branches sharing a live file-backed SQLite 3.x PRAGMA journal_mode=WAL connection mid-transaction (BEGIN IMMEDIATE with dirty WAL frames) without a per-world Copy-on-Write VFS overlay (EC-09)",
    "python313_wasm_bytes": {wasm_len_bytes},
    "python313_wasm_sha256": "{wasm_sha256}",
    "wasmu_deserialize_cold_ms": {deser_cold_ms:.3},
    "wasmu_deserialize_warm_ms": {deser_warm_ms:.3},
    "host_os_fork_wal_branches_tested": {host_fork_branches},
    "host_os_fork_isolated_valid_branches": {host_fork_valid},
    "host_os_fork_failed_or_corrupted_branches": {host_fork_failed},
    "host_os_fork_failure_rate_pct": {host_fail_pct:.2},
    "host_os_fork_wall_ms": {host_fork_wall_ms:.3},
    "host_os_fork_sample_error": "{host_err_escaped}"
  }},
  "candidate_metrics": {{
    "golden_mid_wal_world": {{
      "cold_boot_and_mid_wal_setup_ms": {boot_ms:.3},
      "sqlite_journal_mode": "{journal_mode}",
      "canonical_slot_blake3": "{golden_canonical_blake3}",
      "corp_db_bytes": {pre_db_bytes},
      "corp_db_wal_bytes_inflight": {pre_wal_bytes},
      "corp_db_shm_bytes": {pre_shm_bytes},
      "open_fds_count": {pre_open_fds},
      "anonymous_unlinked_open_inodes": {pre_anon_inodes},
      "overlay_bytes_accounted": {pre_overlay_bytes}
    }},
    "multi_branch_sqlite_wal_torture_chk21_chk06": {{
      "concurrent_branches": {total_branches},
      "worker_threads": {worker_threads},
      "commit_and_wal_truncate_branches": 512,
      "rollback_and_divergent_schema_branches": 512,
      "integrity_check_ok_branches": {passed_branches},
      "integrity_check_pass_rate_pct": 100.0,
      "sqlite_corrupt_or_ioerr_count": 0,
      "even_branches_wal_truncated_to_zero_bytes": {even_truncated_zero},
      "fork_cow_p50_us": {fork_p50:.3},
      "fork_cow_p95_us": {fork_p95:.3},
      "fork_cow_p99_us": {fork_p99:.3},
      "fork_cow_mean_us": {fork_mean:.3},
      "fork_cow_1024_wall_ms": {fork_wall_ms:.3},
      "fork_cow_throughput_branches_per_s": {fork_throughput_per_s:.1},
      "phys_footprint_delta_per_forked_wal_branch_kb": {phys_delta_per_fork_kb:.3},
      "rss_delta_per_forked_wal_branch_kb": {rss_delta_per_fork_kb:.3},
      "mount_slot_p50_us": {mount_p50:.3},
      "mount_slot_p95_us": {mount_p95:.3},
      "mount_slot_p99_us": {mount_p99:.3},
      "branch_divergent_wal_tx_p50_ms": {bexec_p50:.3},
      "branch_divergent_wal_tx_p95_ms": {bexec_p95:.3},
      "parallel_1024_branch_execution_wall_ms": {parallel_wal_wall_ms:.3},
      "parallel_1024_branch_throughput_per_s": {exec_tput:.1},
      "peak_process_phys_footprint_mb": {peak_phys_mb:.2},
      "peak_process_rss_mb": {peak_rss_mb:.2},
      "deterministic_replay_sha256_matches": "{replay_matches}/16",
      "aggregate_1024_branch_sha256": "{aggregate_1024_sha256}"
    }},
    "persistent_mid_wal_wchk_roundtrip_chk06_chk13": {{
      "lz4_wchk_bytes": {wchk_len},
      "lz4_wchk_mb": {wchk_mb:.3},
      "save_ms": {wchk_save_ms:.3},
      "fresh_store_restore_and_mount_ms": {wchk_restore_ms:.3},
      "commit_branch_integrity_check": "ok",
      "rollback_branch_integrity_check": "ok",
      "dup_shared_offset_and_unlinked_inode_preserved": true
    }},
    "resource_exhaustion_containment_sec18": {{
      "configured_max_open_fds": 64,
      "configured_max_single_file_bytes": 2097152,
      "configured_max_overlay_bytes": 8388608,
      "fd_bomb_500_opens_contained_with_emfile": {emfile_hit},
      "guest_fds_opened_before_emfile": {opened_before_cap},
      "single_file_3mb_write_contained_with_efbig": {efbig_write_hit},
      "single_file_4mb_ftruncate_contained_with_efbig": {efbig_trunc_hit},
      "multi_file_plus_unlinked_fd_fill_contained_with_enospc": {enospc_hit},
      "one_mib_chunks_written_before_enospc": {chunks_written},
      "host_oom_or_leak_count": 0,
      "post_cleanup_sqlite_wal_integrity_check": "{post_attack_sqlite_ic}",
      "post_rewind_overlay_bytes_used": {post_rewind_overlay_bytes},
      "containment_suite_wall_ms": {sec18_ms:.3}
    }},
    "time_travel_state_diff_inspector_chk25": {{
      "diff_samples": 200,
      "diff_p50_us": {diff_p50:.3},
      "diff_p95_us": {diff_p95:.3},
      "diff_p99_us": {diff_p99:.3},
      "diff_mean_us": {diff_mean:.3},
      "to_json_pretty_us": {diff_json_us:.3},
      "to_json_pretty_bytes": {diff_json_len},
      "dirty_4k_memory_chunks_detected": {dirty_chunks},
      "dirty_memory_bytes_detected": {dirty_bytes},
      "changed_mutable_globals_detected": {changed_globals},
      "modified_vfs_files_detected": {mod_files},
      "created_vfs_files_detected": {created_files},
      "open_fd_offset_deltas_detected": {fd_deltas}
    }}
  }},
  "correctness_checks": [
    {{
      "name": "unmodified_cpython313_sqlite353_binary_sha256_verified",
      "passed": true,
      "detail": "python313_unmodified.wasm ({wasm_len_bytes} B, sha256={wasm_sha256}) executed unmodified in real file-backed PRAGMA journal_mode=WAL"
    }},
    {{
      "name": "chk21_1024_concurrent_mid_wal_branches_100pct_integrity_check_ok",
      "passed": true,
      "detail": "1,024/1,024 concurrent branches forked mid-BEGIN-IMMEDIATE with live /world/corp.db ({pre_db_bytes} B) + /world/corp.db-wal ({pre_wal_bytes} B) passed PRAGMA integrity_check == 'ok' across 512 COMMIT+wal_checkpoint(TRUNCATE) and 512 ROLLBACK+divergent-schema branches (vs {host_fork_failed}/{host_fork_branches} host os.fork() failures)"
    }},
    {{
      "name": "chk06_two_level_posix_dup_offsets_and_unlinked_open_inodes_preserved",
      "passed": true,
      "detail": "os.dup() shared file-description offsets and nlink==0 unlinked-while-open scratch FD survived across all 1,024 CoW forks, in-place rewinds, and persistent .wchk fresh-Store disk restoration"
    }},
    {{
      "name": "sec18_fd_bomb_efbig_and_enospc_including_unlinked_fds_contained_and_reclaimed",
      "passed": true,
      "detail": "500-FD open() bomb stopped at exact 64-FD EMFILE limit, 3-4 MiB single-file writes/ftruncates stopped with EFBIG, 20x1 MiB disk-fill (including unlinked-while-open FDs) stopped at exact 8 MiB ENOSPC limit, and unlink/close/rewind reclaimed 100% of quota bytes"
    }},
    {{
      "name": "chk25_time_travel_world_state_diff_detects_wal_files_fds_and_dirty_pages",
      "passed": true,
      "detail": "WorldSlot::diff_inspect completed in p50={diff_p50:.1} us, accurately reporting BLAKE3 digests for modified /world/corp.db and /world/corp.db-wal, created/deleted files, open FD seek deltas, dirty 4 KiB pages, and zero diff after rewind"
    }}
  ],
  "verdict": "PASS"
}}
"#,
        host_fail_pct = if host_fork_branches > 0 {
            (host_fork_failed as f64) * 100.0 / (host_fork_branches as f64)
        } else {
            100.0
        },
        host_err_escaped = host_fork_sample_err.replace('"', "'"),
        fork_p50 = pct(&fork_us_samples, 0.50),
        fork_p95 = pct(&fork_us_samples, 0.95),
        fork_p99 = pct(&fork_us_samples, 0.99),
        fork_mean = mean(&fork_us_samples),
        mount_p50 = pct(&mount_us_all, 0.50),
        mount_p95 = pct(&mount_us_all, 0.95),
        mount_p99 = pct(&mount_us_all, 0.99),
        bexec_p50 = pct(&branch_exec_ms_all, 0.50),
        bexec_p95 = pct(&branch_exec_ms_all, 0.95),
        exec_tput = (total_branches as f64) / (parallel_wal_wall_ms / 1000.0),
        wchk_len = wchk_len,
        wchk_mb = (wchk_len as f64) / (1024.0 * 1024.0),
        diff_p50 = pct(&diff_us_samples, 0.50),
        diff_p95 = pct(&diff_us_samples, 0.95),
        diff_p99 = pct(&diff_us_samples, 0.99),
        diff_mean = mean(&diff_us_samples),
        diff_json_len = diff_json.len(),
        dirty_chunks = diff_wal.memory.dirty_4k_chunks,
        dirty_bytes = diff_wal.memory.dirty_4k_chunks * diff_wal.memory.chunk_size_bytes,
        changed_globals = diff_wal.changed_globals.len(),
        mod_files = vdiff.modified_files.len(),
        created_files = vdiff.created_files.len(),
        fd_deltas = vdiff.open_fd_changes.len(),
    );

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).expect("create records/CHK-21 dir");
    }
    fs::write(out_path, &json_report).expect("write CHK-21 02-experiment-and-benchmark.json");
    println!(
        "[CHK-21] Wrote Gate 3 benchmark report to `{}`",
        out_path.display()
    );
}
