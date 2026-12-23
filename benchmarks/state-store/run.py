#!/usr/bin/env python3
"""CTL-04: measure the state store against SQLite and a bare append and flush.

Builds the benchmark, runs every system and policy in its own process, in
alternating order over several rounds, runs the tests, and writes
records/CTL-04/02-experiment-and-benchmark.json. Run it as

    lockf -k ~/.local/share/unified-ci/timing.lock python3 benchmarks/state-store/run.py
"""
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
WLK = ROOT / "vendor/wasmer-next/wlk"
RECORD = ROOT / "records/CTL-04/02-experiment-and-benchmark.json"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", HERE / "target"))
CARGO = ["cargo", "+nightly"]
ROUNDS = 5
POLICIES = {
    "full": "flush the device cache: F_FULLFSYNC on macOS, fdatasync on Linux",
    "os": "plain fsync: survives a process crash, not always power loss",
    "none": "write only: survives a process crash, not an OS crash",
}
SYSTEMS = ("store", "sqlite", "floor", "compaction")


def output(*cmd, **kw):
    return subprocess.check_output(cmd, text=True, **kw).strip()


def load():
    return round(os.getloadavg()[0], 2)


def measure(binary, system, policy):
    work = tempfile.mkdtemp(prefix="ctl04-")
    try:
        return json.loads(output(binary, system, policy, work))
    finally:
        shutil.rmtree(work)


def combine(runs):
    """Median over the rounds of each number, with every round kept."""
    merged = {}
    for name, first in runs[0].items():
        rounds = [run[name] for run in runs]
        if isinstance(first, dict):
            merged[name] = {k: int(statistics.median(r[k] for r in rounds)) for k in first}
            merged[name]["p50_ns_per_round"] = [r["p50_ns"] for r in rounds]
            merged[name]["p99_ns_per_round"] = [r["p99_ns"] for r in rounds]
        elif isinstance(first, str):
            merged[name] = first
        else:
            merged[name] = {"median": int(statistics.median(rounds)), "per_round": rounds}
    return merged


def test(name, *args):
    done = subprocess.run([*CARGO, "test", "--locked", *args], cwd=WLK, text=True, capture_output=True)
    results = re.findall(r"^test result: .*$", done.stdout, re.M)
    notes = re.findall(r"^\d+ kills, .*$", done.stdout, re.M)
    results = [r for r in results if " 0 passed; 0 failed; 0 ignored" not in r]
    return {"name": name, "passed": done.returncode == 0, "detail": "; ".join(results + notes)}


def main():
    subprocess.run([*CARGO, "build", "--release", "--locked"], cwd=HERE, check=True)
    binary = TARGET / "release/state-store-bench"
    runs = {(s, p): [] for s in SYSTEMS for p in POLICIES}
    loads = [load()]
    for i in range(ROUNDS):
        for policy in POLICIES:
            order = SYSTEMS if i % 2 == 0 else SYSTEMS[::-1]
            for system in order:
                runs[system, policy].append(measure(binary, system, policy))
        loads.append(load())
        print(f"round {i + 1}/{ROUNDS}, load {loads[-1]}", file=sys.stderr)
    results = {s: {p: combine(runs[s, p]) for p in POLICIES} for s in SYSTEMS}

    checks = [
        test("cargo test --locked -p wlk-state-store", "-p", "wlk-state-store", "--", "--nocapture"),
        test("cargo test --locked -p wlk-record --features ledger", "-p", "wlk-record", "--features", "ledger"),
    ]
    mac = platform.system() == "Darwin"
    hardware = {
        "cpu": output("sysctl", "-n", "machdep.cpu.brand_string") if mac else platform.processor(),
        "cores": os.cpu_count(),
        "ram_gb": round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30, 1),
        "os": platform.platform(),
        "compiler": output("rustc", "+nightly", "--version"),
    }
    record = {
        "schema_version": "1.0.0",
        "subfeature_id": "CTL-04",
        "capability_ids": ["CTL-04"],
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "hardware": hardware,
        "reproduce_command": "lockf -k ~/.local/share/unified-ci/timing.lock python3 benchmarks/state-store/run.py",
        "candidate_ref": output("git", "-C", str(ROOT), "rev-parse", "HEAD"),
        "method": (
            f"{ROUNDS} rounds, one process per system, policy and round, in alternating order. 10,000 records of "
            "256 bytes. write: one thread replaces a record at its expected version. write_8_threads: eight "
            "threads each replace their own record. durable_store_100k_records rewrites 100,000 records six times, "
            "1,000 per commit; its max_ns is a commit that also had to compact the log. Per number, the table holds the median of the rounds. The "
            "clock ticks every 42 ns on this machine, so reads and renewals are only known to that step. "
            "SQLite is upstream's, built by the rusqlite crate, in WAL mode with cached statements and one connection "
            "per thread. macOS's own copy is not used: with fullfsync on it issues F_BARRIERFSYNC, a weaker flush."
        ),
        "contention": {
            "note": "Other builders were compiling on this machine during the run. Compare systems within this file only.",
            "load_1m_before_and_after_each_round": loads,
        },
        "policies": POLICIES,
        "baseline_metrics": {"sqlite_wal": results["sqlite"], "bare_append_and_flush": results["floor"]},
        "candidate_metrics": {
            "durable_store": results["store"],
            "durable_store_100k_records": results["compaction"],
        },
        "competitor_comparisons": [
            {"name": "etcd", "result": "NOT MEASURED", "reason": "Not installed, and downloads were not allowed."},
            {"name": "FoundationDB", "result": "NOT MEASURED", "reason": "Not installed, and downloads were not allowed."},
        ],
        "correctness_checks": checks,
        "verdict": "PASS" if all(c["passed"] for c in checks) else "FAIL",
    }
    RECORD.write_text(json.dumps(record, indent=2) + "\n")
    print(record["verdict"], [c["detail"] for c in checks])


if __name__ == "__main__":
    main()
