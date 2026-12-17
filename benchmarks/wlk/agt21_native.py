"""AGT-21 native CPython baselines for idle memory and wake latency.

Runs the same workload as the WASIX world (benchmarks/omniworld/agt21_workload.py)
in native CPython on this Mac and measures three ways to idle and wake it:

1. pause: a zygote forks one process per world, builds it, then SIGSTOPs it.
   Wake is SIGCONT plus one request over a pipe. The process keeps its RAM.
2. pickle: the world pickles its heap and RNG, backs up SQLite to a file,
   records the log offset and exits. Wake loads all of it into an interpreter
   that has already imported the modules (warm) or a new process (cold).
   An uncommitted SQLite transaction cannot be carried over this way.
3. cold start: a new process imports the workload, rebuilds the world from
   scratch and answers one request.

Run each timed section under the shared lock:
    lockf -k ~/.local/share/unified-ci/timing.lock /opt/homebrew/bin/python3.14 benchmarks/wlk/agt21_native.py OUT.json
"""

import ctypes
import json
import os
import pickle
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKLOAD = (ROOT / "benchmarks/omniworld/agt21_workload.py").read_text()
WORLDS = 16
ROUNDS = 12
PY = sys.executable

_libproc = ctypes.CDLL("/usr/lib/libproc.dylib")


def memory(pid):
    """(ri_phys_footprint, ri_resident_size) of a process, in bytes."""
    buf = (ctypes.c_uint64 * 64)()
    if _libproc.proc_pid_rusage(pid, 2, buf) != 0:
        return (0, 0)
    return (buf[9], buf[8])


def stats(v):
    v = sorted(v)
    pick = lambda p: v[round((len(v) - 1) * p)]
    return {"n": len(v), "p50_ms": pick(0.5), "p95_ms": pick(0.95), "p99_ms": pick(0.99),
            "mean_ms": sum(v) / len(v), "min_ms": v[0], "max_ms": v[-1]}


def serve(seed, root, rfd, wfd):
    """Child: build one world, then answer one request per line."""
    ns = {}
    exec(WORKLOAD, ns)
    ns["_build"](seed, root)
    r, w = os.fdopen(rfd, "r"), os.fdopen(wfd, "w")
    w.write("ready|" + ns["_fp"]() + "\n"); w.flush()
    for line in r:
        cmd, arg = line.split()
        if cmd == "req":
            w.write(ns["_request"](int(arg)) + "\n")
        elif cmd == "pickle":
            w.write(hibernate(ns, arg) + "\n")
        w.flush()
        if cmd == "pickle":
            os._exit(0)


def hibernate(ns, path):
    """Write heap + RNG pickle, SQLite backup and log offset; return the fingerprint."""
    fp = ns["_fp"]()
    db, log = ns["db"], ns["log"]
    # backup() waits forever on a connection with an open write transaction,
    # so serialize the connection's own view of the database instead.
    with open(path + ".pkl", "wb") as f:
        pickle.dump((ns["heap"], ns["rng"].getstate(), log.name, log.tell(), db.serialize()), f, protocol=5)
        f.flush(); os.fsync(f.fileno())
    return fp


WAKE = r"""
import pickle, sqlite3, random
def _wake(path):
    global heap, db, log, rng
    with open(path + ".pkl", "rb") as f:
        heap, state, name, pos, image = pickle.load(f)
    rng = random.Random(); rng.setstate(state)
    db = sqlite3.connect(":memory:", isolation_level=None)
    db.deserialize(image)
    log = open(name, "a+"); log.seek(pos)
"""


def spawn_world(seed, root):
    """Fork a world process from this (already importing) zygote."""
    pr, cw = os.pipe()
    cr, pw = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(pr); os.close(pw)
        try:
            serve(seed, root, cr, cw)
        finally:
            os._exit(0)
    os.close(cr); os.close(cw)
    r, w = os.fdopen(pr, "r"), os.fdopen(pw, "w")
    fp = r.readline().strip().split("|", 1)[1]
    return pid, r, w, fp


def ask(r, w, line):
    w.write(line + "\n"); w.flush()
    return r.readline().strip()


def pause_resume(tmp):
    worlds = []
    for seed in range(1, WORLDS + 1):
        d = tmp / f"pause-{seed}"; d.mkdir()
        worlds.append(spawn_world(seed, str(d)))
    for pid, *_ in worlds:
        os.kill(pid, signal.SIGSTOP)
    time.sleep(0.5)
    idle = [memory(pid) for pid, *_ in worlds]
    lat = []
    for rnd in range(ROUNDS):
        for k in range(WORLDS):
            pid, r, w, _ = worlds[(k * 5 + rnd) % WORLDS]
            t = time.perf_counter()
            os.kill(pid, signal.SIGCONT)
            ask(r, w, f"req {7 + rnd}")
            lat.append((time.perf_counter() - t) * 1000)
            os.kill(pid, signal.SIGSTOP)
    for pid, r, w, _ in worlds:
        os.kill(pid, signal.SIGKILL); os.waitpid(pid, 0)
    return {
        "idle_phys_footprint_per_world_bytes": sum(p for p, _ in idle) / len(idle),
        "idle_rss_per_world_bytes": sum(r for _, r in idle) / len(idle),
        "sigcont_to_first_completed_request_ms": stats(lat),
    }


def pickle_restore(tmp):
    images, fps, hib = [], [], []
    for seed in range(1, WORLDS + 1):
        d = tmp / f"pickle-{seed}"; d.mkdir()
        pid, r, w, fp = spawn_world(seed, str(d))
        path = str(d / "world")
        t = time.perf_counter()
        got = ask(r, w, f"pickle {path}")
        hib.append((time.perf_counter() - t) * 1000)
        os.waitpid(pid, 0)
        images.append(path); fps.append(fp)
        assert got == fp
    size = sum(os.path.getsize(p + ".pkl") for p in images) / len(images)
    # Warm interpreter: modules imported once, then each wake loads one world.
    ns = {}
    exec(WORKLOAD, ns); exec(WAKE, ns)
    warm, parity = [], []
    for i in range(WORLDS):
        ns["_wake"](images[i])
        parity.append(ns["_fp"]() == fps[i])
        ns["log"].close()
    for rnd in range(ROUNDS):
        for k in range(WORLDS):
            i = (k * 5 + rnd) % WORLDS
            t = time.perf_counter()
            ns["_wake"](images[i])
            ns["_request"](7 + rnd)
            warm.append((time.perf_counter() - t) * 1000)
            ns["log"].close()
    # Cold process: spawn, import, load, answer.
    cold = []
    script = WORKLOAD + WAKE + "\nimport sys\n_wake(sys.argv[1])\nprint(_request(7))\n"
    for i in range(WORLDS):
        t = time.perf_counter()
        subprocess.run([PY, "-c", script, images[i]], check=True, capture_output=True)
        cold.append((time.perf_counter() - t) * 1000)
    return {
        "hibernate_pickle_plus_sqlite_serialize_ms": stats(hib),
        "image_bytes_per_world": size,
        "warm_interpreter_load_to_first_completed_request_ms": stats(warm),
        "cold_process_load_to_first_completed_request_ms": stats(cold),
        "fingerprint_sha256_parity_before_any_request": parity,
        "note": "checked right after the first restore; the fingerprint includes db.in_transaction, which pickle cannot carry, so the uncommitted insert comes back as plain data outside any transaction",
        "uncommitted_sqlite_transaction_preserved": False,
        "open_file_preserved": "reopened by name and offset",
    }


def cold_start(tmp):
    lat = []
    for seed in range(1, WORLDS + 1):
        d = tmp / f"cold-{seed}"; d.mkdir()
        script = WORKLOAD + f"\n_build({seed}, {str(d)!r})\nprint(_request(7))\n"
        t = time.perf_counter()
        subprocess.run([PY, "-c", script], check=True, capture_output=True)
        lat.append((time.perf_counter() - t) * 1000)
    return {"process_start_build_world_first_request_ms": stats(lat)}


def main(out):
    exec(WORKLOAD, {})  # zygote imports the modules before forking
    load_before = os.getloadavg()
    with tempfile.TemporaryDirectory(dir=os.path.expanduser("~/.local/share/unified-ci/agt-21-2026-12-17")) as t:
        tmp = Path(t)
        result = {
            "python": sys.version.split()[0],
            "load_average_before": load_before,
            "pause_resume_fork_sigstop": pause_resume(tmp),
            "pickle_restore": pickle_restore(tmp),
            "cold_start": cold_start(tmp),
            "load_average_after": os.getloadavg(),
        }
    Path(out).write_text(json.dumps(result, indent=2))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main(sys.argv[1])
