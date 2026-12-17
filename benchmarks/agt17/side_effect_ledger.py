#!/usr/bin/env python3
"""AGT-17: compare the WLK side-effect ledger with other durable, tamper-evident logs.

Every system appends the same record (agent, branch, turn, tool, call digest,
request digest, wall time) and is measured at the same sync policy:

  full  device cache flush: F_FULLFSYNC on macOS (SQLite fullfsync=ON;
        immudb synced mode, whose Go runtime issues F_FULLFSYNC on darwin)
  os    plain fsync, no device cache flush (not available for immudb)

Usage:
  side_effect_ledger.py all --out results.json      # every measurement, each under the shared timing lock
  side_effect_ledger.py run <system> <metric> ...   # one measurement, prints JSON

Environment: AGT17_HOME (work folder), AGT17_BENCH (Rust ledger_bench binary),
AGT17_IMMUDB (immudb server binary), AGT17_PYTHON (Python with immudb-py).
"""

import fcntl
import hashlib
import json
import os
import signal
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

HOME = Path(os.environ.get("AGT17_HOME", Path.home() / ".local/share/unified-ci/agt-17-2026-12-17"))
BENCH = os.environ.get("AGT17_BENCH", str(HOME / "target/release/examples/ledger_bench"))
IMMUDB = os.environ.get("AGT17_IMMUDB", str(HOME / "immudb-bottle/immudb/1.12.3/bin/immudb"))
PYTHON = os.environ.get("AGT17_PYTHON", str(HOME / "venv/bin/python"))
LOCK = Path.home() / ".local/share/unified-ci/timing.lock"
RUNS = HOME / "runs"
IMMUDB_PORT = 33_717
AGENT, TOOL = "agent-0007", "send_email"

# Workload sizes shared by every system.
LATENCY_N = {"full": 300, "os": 3000}
THROUGHPUT = {"full": [(1, 400), (16, 3200), (64, 6400)], "os": [(1, 3000), (16, 16000)]}
BUILD_N = 100_000
PROOFS = 200
CHAIN_PROOFS = 20  # a hash-chain proof replays every later record
KILL_AFTER_S = 2.0
if os.environ.get("AGT17_SMALL"):  # smoke test of the harness only
    LATENCY_N, BUILD_N, PROOFS, CHAIN_PROOFS = {"full": 20, "os": 50}, 2_000, 10, 3
    THROUGHPUT = {"full": [(1, 20), (16, 160)], "os": [(1, 50), (16, 160)]}


def request(turn):
    return json.dumps({"to": f"user{turn}@example.test", "template": "receipt"}, separators=(",", ":")).encode()


def call_hash(tool, req):
    h = hashlib.sha256()
    h.update(len(tool).to_bytes(8, "little"))
    h.update(tool.encode())
    h.update(len(req).to_bytes(8, "little"))
    h.update(req)
    return h.hexdigest()


def record(branch, turn):
    req = request(turn)
    return {
        "agent": AGENT,
        "branch": branch,
        "turn": turn,
        "tool": TOOL,
        "call_hash": call_hash(TOOL, req),
        "request_hash": hashlib.sha256(req).hexdigest(),
        "unix_nanos": time.time_ns(),
    }


def summary(ns):
    ns = sorted(ns)
    pick = lambda q: ns[round((len(ns) - 1) * q)]
    return {"n": len(ns), "p50_ns": pick(0.5), "p95_ns": pick(0.95), "p99_ns": pick(0.99),
            "max_ns": ns[-1], "mean_ns": round(sum(ns) / len(ns))}


def full_fsync(fd):
    fcntl.fcntl(fd, fcntl.F_FULLFSYNC)


def fresh(name):
    RUNS.mkdir(parents=True, exist_ok=True)
    path = RUNS / name
    subprocess.run(["rm", "-rf", str(path)], check=True)
    return path


# --- Plain JSONL hash chain: the simple baseline -------------------------------------------

class Jsonl:
    def __init__(self, path, policy):
        self.f = open(path, "ab")
        self.policy = policy
        self.prev = "0" * 64
        self.lock = threading.Lock()

    def append(self, rec):
        with self.lock:
            body = json.dumps(rec, separators=(",", ":"), sort_keys=True)
            h = hashlib.sha256((self.prev + body).encode()).hexdigest()
            self.f.write(f'{{"chain":"{h}","rec":{body}}}\n'.encode())
            self.f.flush()
            if self.policy == "full":
                full_fsync(self.f.fileno())
            elif self.policy == "os":
                os.fsync(self.f.fileno())
            self.prev = h


def jsonl_verify(path, trim=False):
    """Recompute the chain. A last line without a newline is a torn write."""
    data = Path(path).read_bytes()
    prev, count, good = "0" * 64, 0, 0
    for line in data.split(b"\n"):
        if not line:
            break
        if good + len(line) >= len(data):  # no newline: torn tail
            break
        row = json.loads(line)
        body = json.dumps(row["rec"], separators=(",", ":"), sort_keys=True)
        h = hashlib.sha256((prev + body).encode()).hexdigest()
        if h != row["chain"]:
            raise ValueError(f"chain mismatch at entry {count}")
        prev, count, good = h, count + 1, good + len(line) + 1
    if trim and good < len(data):
        with open(path, "r+b") as f:
            f.truncate(good)
            full_fsync(f.fileno())
    return count, len(data) - good


# --- SQLite WAL with a hash-chain column ----------------------------------------------------

SCHEMA = """CREATE TABLE IF NOT EXISTS effects(
  seq INTEGER PRIMARY KEY, agent TEXT NOT NULL, branch TEXT NOT NULL, turn INTEGER NOT NULL,
  tool TEXT NOT NULL, call_hash TEXT NOT NULL, request_hash TEXT NOT NULL, unix_nanos INTEGER NOT NULL,
  chain TEXT NOT NULL, UNIQUE(agent, branch, turn, call_hash))"""
COLUMNS = ("agent", "branch", "turn", "tool", "call_hash", "request_hash", "unix_nanos")


def sqlite_open(path, policy):
    db = sqlite3.connect(path, isolation_level=None, check_same_thread=False, timeout=120)
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("PRAGMA synchronous=" + ("OFF" if policy == "none" else "FULL"))
    db.execute("PRAGMA fullfsync=" + ("ON" if policy == "full" else "OFF"))
    db.execute("PRAGMA checkpoint_fullfsync=" + ("ON" if policy == "full" else "OFF"))
    db.execute(SCHEMA)
    return db


def sqlite_chain(prev, rec):
    return hashlib.sha256((prev + "|".join(str(rec[c]) for c in COLUMNS)).encode()).hexdigest()


def sqlite_append(db, rec):
    db.execute("BEGIN IMMEDIATE")
    row = db.execute("SELECT chain FROM effects ORDER BY seq DESC LIMIT 1").fetchone()
    chain = sqlite_chain(row[0] if row else "0" * 64, rec)
    db.execute("INSERT INTO effects(agent,branch,turn,tool,call_hash,request_hash,unix_nanos,chain) VALUES(?,?,?,?,?,?,?,?)",
               (*[rec[c] for c in COLUMNS], chain))
    db.execute("COMMIT")


def sqlite_verify(path):
    db = sqlite3.connect(path)
    prev, count = "0" * 64, 0
    for row in db.execute("SELECT agent,branch,turn,tool,call_hash,request_hash,unix_nanos,chain FROM effects ORDER BY seq"):
        rec = dict(zip(COLUMNS, row[:7]))
        prev = sqlite_chain(prev, rec)
        if prev != row[7]:
            raise ValueError(f"chain mismatch at entry {count}")
        count += 1
    db.close()
    return count


def sqlite_bytes(path):
    return sum(os.path.getsize(p) for p in (path, f"{path}-wal", f"{path}-shm") if os.path.exists(p))


# --- immudb ---------------------------------------------------------------------------------

def immudb_start(data, synced=True):
    args = [IMMUDB, "--dir", str(data), "--address", "127.0.0.1", "--port", str(IMMUDB_PORT),
            "--web-server=false", "--metrics-server=false", "--pgsql-server=false",
            f"--synced={'true' if synced else 'false'}", "--logdir", str(data) + "-log"]
    start = time.perf_counter_ns()
    proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    client = immudb_client(deadline=120)
    return proc, client, time.perf_counter_ns() - start


def immudb_client(deadline=30):
    from immudb import ImmudbClient
    end = time.time() + deadline
    while True:
        try:
            with socket.create_connection(("127.0.0.1", IMMUDB_PORT), timeout=1):
                pass
            c = ImmudbClient(f"127.0.0.1:{IMMUDB_PORT}")
            # Default credentials of this throwaway local server, bound to loopback.
            c.login("immudb", "immudb")
            return c
        except Exception:
            if time.time() > end:
                raise
            time.sleep(0.01)


def immudb_key(rec):
    return f"{rec['agent']}/{rec['branch']}/{rec['turn']}/{rec['call_hash']}".encode()


def immudb_value(rec):
    return json.dumps(rec, separators=(",", ":"), sort_keys=True).encode()


def immudb_stop(proc):
    proc.send_signal(signal.SIGTERM)
    try:
        proc.wait(30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def du(path):
    return int(subprocess.check_output(["du", "-sk", str(path)]).split()[0]) * 1024


# --- single measurements --------------------------------------------------------------------

def threaded(threads, total, make_appender):
    """Each worker appends total/threads records on its own branch."""
    results = [None] * threads
    barrier = threading.Barrier(threads + 1)

    def work(t):
        append = make_appender(t)
        branch = f"fork-{t}"
        barrier.wait()
        ns = []
        for turn in range(total // threads):
            rec = record(branch, turn)
            s = time.perf_counter_ns()
            append(rec)
            ns.append(time.perf_counter_ns() - s)
        results[t] = ns

    workers = [threading.Thread(target=work, args=(t,)) for t in range(threads)]
    for w in workers:
        w.start()
    barrier.wait()
    start = time.perf_counter_ns()
    for w in workers:
        w.join()
    secs = (time.perf_counter_ns() - start) / 1e9
    ns = [x for r in results for x in r]
    return {"threads": threads, "appends": len(ns), "seconds": round(secs, 6),
            "appends_per_s": round(len(ns) / secs, 1), "latency": summary(ns)}


def run(system, metric, *args):
    if system == "wlk":
        return run_wlk(metric, *args)
    if system == "jsonl":
        return run_jsonl(metric, *args)
    if system == "sqlite":
        return run_sqlite(metric, *args)
    if system == "immudb":
        return run_immudb(metric, *args)
    if system == "floor":
        return run_floor(metric, *args)
    raise SystemExit(f"unknown system {system}")


def run_floor(metric, policy):
    """The device floor: append one 128-byte record and sync, with no hashing,
    encoding or indexing. No durable log on this disk can be faster per write."""
    assert metric == "latency"
    sync = full_fsync if policy == "full" else os.fsync
    path = fresh("floor.log")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    record, ns = b"x" * 127 + b"\n", []
    try:
        for _ in range(LATENCY_N[policy]):
            start = time.perf_counter_ns()
            os.write(fd, record)
            sync(fd)
            ns.append(time.perf_counter_ns() - start)
    finally:
        os.close(fd)
    return {"latency": summary(ns)}


def bench(*args):
    return json.loads(subprocess.check_output([BENCH, *map(str, args)]))


def kill_writer(cmd, victim=None):
    """Start a writer that prints each acknowledged sequence, then kill -9 the
    process that owns the log (the writer itself, or a server) mid-write."""
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE)
    acked = []
    reader = threading.Thread(target=lambda: acked.extend(int(x) for x in proc.stdout))
    reader.start()
    time.sleep(KILL_AFTER_S)
    for p in (victim, proc):
        if p is not None:
            p.send_signal(signal.SIGKILL)
            p.wait()
    reader.join()
    return len(acked)


def run_wlk(metric, policy="full"):
    if metric == "latency":
        return bench("latency", fresh("wlk-lat.wlkl"), policy, LATENCY_N[policy])
    if metric == "effect":
        return {mode: bench("effect", fresh(f"wlk-eff-{mode}.wlkl"), policy, LATENCY_N[policy] // 2, mode)
                for mode in ("sync", "deferred")}
    if metric == "overhead":
        n = {"full": 200, "os": 3000, "none": 20000}[policy]
        return bench("overhead", fresh(f"wlk-oh-{policy}.wlkl"), policy, n)
    if metric == "memory":
        path = fresh("wlk-mem.wlkl")
        bench("build", path, 1_000_000)
        return bench("memory", path)
    if metric == "throughput":
        return [bench("throughput", fresh(f"wlk-tp{t}.wlkl"), policy, t, n) for t, n in THROUGHPUT[policy]]
    if metric == "build":
        return bench("build", fresh("wlk-big.wlkl"), BUILD_N)
    if metric == "verify":
        return bench("verify", RUNS / "wlk-big.wlkl", 5)
    if metric == "prove":
        return bench("prove", RUNS / "wlk-big.wlkl", PROOFS)
    if metric == "recover":
        path = RUNS / "wlk-crash.wlkl"
        subprocess.run(["cp", str(RUNS / "wlk-big.wlkl"), str(path)], check=True)
        before = BUILD_N
        acked = kill_writer([BENCH, "writer", str(path), "full"])
        out = bench("recover", path)
        out.update(acked_after_build=acked, lost_acknowledged=max(0, before + acked - out["entries"]))
        return out
    raise SystemExit(metric)


def run_jsonl(metric, policy="full"):
    if metric == "latency":
        log = Jsonl(fresh("jsonl-lat.jsonl"), policy)
        ns = []
        for turn in range(LATENCY_N[policy]):
            rec = record("main", turn)
            s = time.perf_counter_ns()
            log.append(rec)
            ns.append(time.perf_counter_ns() - s)
        return {"latency": summary(ns), "file_bytes": os.path.getsize(log.f.name)}
    if metric == "throughput":
        out = []
        for t, n in THROUGHPUT[policy]:
            log = Jsonl(fresh(f"jsonl-tp{t}.jsonl"), policy)
            out.append(threaded(t, n, lambda _t: log.append))
        return out
    if metric == "build":
        path = fresh("jsonl-big.jsonl")
        log = Jsonl(path, "none")
        for turn in range(BUILD_N):
            log.append(record("main", turn))
        log.f.close()
        return {"entries": BUILD_N, "file_bytes": os.path.getsize(path)}
    if metric == "verify":
        ns = []
        for _ in range(5):
            s = time.perf_counter_ns()
            count, torn = jsonl_verify(RUNS / "jsonl-big.jsonl")
            ns.append(time.perf_counter_ns() - s)
        return {"entries": count, "verify": summary(ns)}
    if metric == "prove":
        # A hash chain proves entry i only by replaying every later record.
        data = (RUNS / "jsonl-big.jsonl").read_bytes().split(b"\n")[:-1]
        ns, sizes = [], []
        for i in range(CHAIN_PROOFS):
            index = (i * 7_919) % len(data)
            s = time.perf_counter_ns()
            proof = data[index:]
            prev = json.loads(data[index - 1])["chain"] if index else "0" * 64
            for line in proof:
                row = json.loads(line)
                body = json.dumps(row["rec"], separators=(",", ":"), sort_keys=True)
                prev = hashlib.sha256((prev + body).encode()).hexdigest()
            assert prev == json.loads(data[-1])["chain"]
            ns.append(time.perf_counter_ns() - s)
            sizes.append(sum(len(x) + 1 for x in proof))
        return {"entries": len(data), "proof_bytes_max": max(sizes), "proof_bytes_median": sorted(sizes)[len(sizes) // 2],
                "prove_and_verify": summary(ns)}
    if metric == "recover":
        path = RUNS / "jsonl-crash.jsonl"
        subprocess.run(["cp", str(RUNS / "jsonl-big.jsonl"), str(path)], check=True)
        acked = kill_writer([sys.executable, __file__, "writer", "jsonl", str(path)])
        s = time.perf_counter_ns()
        count, torn = jsonl_verify(path, trim=True)
        ns = time.perf_counter_ns() - s
        return {"recover_ns": ns, "entries": count, "dropped_bytes": torn, "acked_after_build": acked,
                "lost_acknowledged": max(0, BUILD_N + acked - count)}
    raise SystemExit(metric)


def run_sqlite(metric, policy="full"):
    if metric == "latency":
        path = fresh("sqlite-lat.db")
        db = sqlite_open(path, policy)
        ns = []
        for turn in range(LATENCY_N[policy]):
            rec = record("main", turn)
            s = time.perf_counter_ns()
            sqlite_append(db, rec)
            ns.append(time.perf_counter_ns() - s)
        db.close()
        return {"latency": summary(ns), "file_bytes": sqlite_bytes(path)}
    if metric == "throughput":
        out = []
        for t, n in THROUGHPUT[policy]:
            path = fresh(f"sqlite-tp{t}.db")
            sqlite_open(path, policy).close()
            out.append(threaded(t, n, lambda _t: (lambda db: lambda rec: sqlite_append(db, rec))(sqlite_open(path, policy))))
        return out
    if metric == "build":
        path = fresh("sqlite-big.db")
        db = sqlite_open(path, "none")
        prev = "0" * 64
        db.execute("BEGIN")
        for turn in range(BUILD_N):
            rec = record("main", turn)
            prev = sqlite_chain(prev, rec)
            db.execute("INSERT INTO effects(agent,branch,turn,tool,call_hash,request_hash,unix_nanos,chain) VALUES(?,?,?,?,?,?,?,?)",
                       (*[rec[c] for c in COLUMNS], prev))
        db.execute("COMMIT")
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        db.close()
        return {"entries": BUILD_N, "file_bytes": sqlite_bytes(path)}
    if metric == "verify":
        ns = []
        for _ in range(5):
            s = time.perf_counter_ns()
            count = sqlite_verify(RUNS / "sqlite-big.db")
            ns.append(time.perf_counter_ns() - s)
        return {"entries": count, "verify": summary(ns)}
    if metric == "prove":
        db = sqlite3.connect(RUNS / "sqlite-big.db")
        rows = db.execute("SELECT agent,branch,turn,tool,call_hash,request_hash,unix_nanos,chain FROM effects ORDER BY seq").fetchall()
        ns, sizes = [], []
        for i in range(CHAIN_PROOFS):
            index = (i * 7_919) % len(rows)
            s = time.perf_counter_ns()
            prev = rows[index - 1][7] if index else "0" * 64
            proof = rows[index:]
            for row in proof:
                prev = sqlite_chain(prev, dict(zip(COLUMNS, row[:7])))
            assert prev == rows[-1][7]
            ns.append(time.perf_counter_ns() - s)
            sizes.append(sum(len("|".join(map(str, r[:7]))) for r in proof))
        return {"entries": len(rows), "proof_bytes_max": max(sizes), "proof_bytes_median": sorted(sizes)[len(sizes) // 2],
                "prove_and_verify": summary(ns)}
    if metric == "recover":
        path = RUNS / "sqlite-crash.db"
        subprocess.run(["cp", str(RUNS / "sqlite-big.db"), str(path)], check=True)
        acked = kill_writer([sys.executable, __file__, "writer", "sqlite", str(path)])
        s = time.perf_counter_ns()
        db = sqlite3.connect(path)
        db.execute("SELECT count(*) FROM effects").fetchone()
        open_ns = time.perf_counter_ns() - s
        db.close()
        count = sqlite_verify(path)
        ns = time.perf_counter_ns() - s
        return {"recover_ns": ns, "open_and_count_ns": open_ns, "entries": count, "acked_after_build": acked,
                "lost_acknowledged": max(0, BUILD_N + acked - count)}
    raise SystemExit(metric)


def run_immudb(metric, policy="full"):
    assert policy == "full", "immudb only offers synced (F_FULLFSYNC) or unsynced commits"
    if metric in ("latency", "throughput"):
        data = fresh(f"immudb-{metric}")
        proc, client, _ = immudb_start(data)
        try:
            if metric == "latency":
                ns = []
                for turn in range(LATENCY_N[policy]):
                    rec = record("main", turn)
                    s = time.perf_counter_ns()
                    client.set(immudb_key(rec), immudb_value(rec))
                    ns.append(time.perf_counter_ns() - s)
                return {"latency": summary(ns), "dir_bytes": du(data)}
            out = []
            for t, n in THROUGHPUT[policy]:
                def appender(_t):
                    c = immudb_client()
                    return lambda rec: c.set(immudb_key(rec), immudb_value(rec))
                out.append(threaded(t, n, appender))
            return out
        finally:
            immudb_stop(proc)
    if metric == "build":
        # One transaction per effect, as in live use. Unsynced only to save build time.
        data = fresh("immudb-big")
        proc, client, _ = immudb_start(data, synced=False)
        try:
            threaded(8, BUILD_N, lambda _t: (lambda c: lambda rec: c.set(immudb_key(rec), immudb_value(rec)))(immudb_client()))
            tx = client.currentState().txId
        finally:
            immudb_stop(proc)
        return {"entries": BUILD_N, "transactions": tx, "dir_bytes": du(data)}
    if metric == "verify":
        # Client-side audit: verify every transaction against the client's trusted state.
        proc, client, _ = immudb_start(RUNS / "immudb-big")
        try:
            last = client.currentState().txId
            s = time.perf_counter_ns()
            for tx in range(1, last + 1):
                client.verifiedTxById(tx)
            ns = time.perf_counter_ns() - s
            return {"entries": last, "verify": summary([ns]), "method": "verifiedTxById for every transaction"}
        finally:
            immudb_stop(proc)
    if metric == "prove":
        from immudb.grpc import schema_pb2
        proc, client, _ = immudb_start(RUNS / "immudb-big")
        try:
            state = client.currentState()
            ns, raw_ns, sizes, proof_sizes = [], [], [], []
            for i in range(PROOFS):
                turn = (i * 7_919) % (BUILD_N // 8)
                key = immudb_key(dict(agent=AGENT, branch=f"fork-{i % 8}", turn=turn, call_hash=call_hash(TOOL, request(turn))))
                s = time.perf_counter_ns()
                client.verifiedGet(key)
                ns.append(time.perf_counter_ns() - s)
                req = schema_pb2.VerifiableGetRequest(keyRequest=schema_pb2.KeyRequest(key=key), proveSinceTx=state.txId)
                s = time.perf_counter_ns()
                ventry = client._stub.VerifiableGet(req)
                raw_ns.append(time.perf_counter_ns() - s)
                sizes.append(ventry.ByteSize())
                proof_sizes.append(ventry.inclusionProof.ByteSize() + ventry.verifiableTx.dualProof.ByteSize())
            return {"entries": state.txId, "proof_bytes_max": max(proof_sizes), "response_bytes_max": max(sizes),
                    "verified_get": summary(ns), "raw_verifiable_get": summary(raw_ns)}
        finally:
            immudb_stop(proc)
    if metric == "recover":
        data = RUNS / "immudb-crash"
        subprocess.run(["rm", "-rf", str(data), str(data) + "-log"], check=True)
        subprocess.run(["cp", "-R", str(RUNS / "immudb-big"), str(data)], check=True)
        proc, client, _ = immudb_start(data)
        acked = kill_writer([PYTHON, __file__, "writer", "immudb", "-"], victim=proc)
        proc, client, ns = immudb_start(data)
        try:
            last = record("crash", acked - 1) if acked else None
            present = True
            if last:
                try:
                    client.get(f"{AGENT}/crash/{acked - 1}/{last['call_hash']}".encode())
                except Exception:
                    present = False
            return {"recover_ns": ns, "transactions": client.currentState().txId, "acked_after_build": acked,
                    "last_acknowledged_present": present, "method": "server restart until login succeeds"}
        finally:
            immudb_stop(proc)
    raise SystemExit(metric)


def writer(system, path):
    """Append until killed. Print each acknowledged sequence after it is durable."""
    out = sys.stdout
    if system == "jsonl":
        log = Jsonl(path, "full")
        log.prev = json.loads(Path(path).read_bytes().rstrip(b"\n").rsplit(b"\n", 1)[-1])["chain"]
        append = log.append
    elif system == "sqlite":
        db = sqlite_open(path, "full")
        append = lambda rec: sqlite_append(db, rec)
    else:
        c = immudb_client()
        append = lambda rec: c.set(immudb_key(rec), immudb_value(rec))
    for turn in range(10**9):
        append(record("crash", turn))
        out.write(f"{turn}\n")
        out.flush()


PLAN = [
    ("wlk", "build"), ("jsonl", "build"), ("sqlite", "build"), ("immudb", "build"),
    ("wlk", "latency", "full"), ("jsonl", "latency", "full"), ("sqlite", "latency", "full"), ("immudb", "latency", "full"),
    ("wlk", "latency", "os"), ("jsonl", "latency", "os"), ("sqlite", "latency", "os"),
    ("floor", "latency", "full"), ("floor", "latency", "os"),
    ("wlk", "effect", "full"),
    ("wlk", "overhead", "none"), ("wlk", "overhead", "os"), ("wlk", "overhead", "full"), ("wlk", "memory"),
    ("wlk", "throughput", "full"), ("jsonl", "throughput", "full"), ("sqlite", "throughput", "full"), ("immudb", "throughput", "full"),
    ("wlk", "throughput", "os"), ("jsonl", "throughput", "os"), ("sqlite", "throughput", "os"),
    ("wlk", "verify"), ("jsonl", "verify"), ("sqlite", "verify"), ("immudb", "verify"),
    ("wlk", "prove"), ("jsonl", "prove"), ("sqlite", "prove"), ("immudb", "prove"),
    ("wlk", "recover"), ("jsonl", "recover"), ("sqlite", "recover"), ("immudb", "recover"),
]


def main():
    if sys.argv[1] == "run":
        print(json.dumps(run(*sys.argv[2:])))
        return
    if sys.argv[1] == "writer":
        writer(sys.argv[2], sys.argv[3])
        return
    assert sys.argv[1] == "all" and sys.argv[2] == "--out"
    out_path = Path(sys.argv[3])
    only = set(sys.argv[4:])
    results = json.loads(out_path.read_text()) if out_path.exists() else {}
    for step in PLAN:
        name = "/".join(step)
        if (only and step[0] not in only and name not in only) or name in results:
            continue
        load = os.getloadavg()
        start = time.time()
        proc = subprocess.run(["lockf", "-k", str(LOCK), PYTHON, __file__, "run", *step],
                              capture_output=True, text=True)
        if proc.returncode != 0:
            results[name] = {"error": proc.stderr[-2000:]}
        else:
            results[name] = {"result": json.loads(proc.stdout.strip().splitlines()[-1]),
                             "load_before": [round(x, 2) for x in load],
                             "load_after": [round(x, 2) for x in os.getloadavg()],
                             "wall_s": round(time.time() - start, 2)}
        out_path.write_text(json.dumps(results, indent=1))
        print(name, json.dumps(results[name])[:300], flush=True)


if __name__ == "__main__":
    main()
