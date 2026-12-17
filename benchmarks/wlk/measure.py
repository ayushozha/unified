"""Run one release test per process and capture its measurements."""

import hashlib
import json
import math
import os
import platform
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from latency import hdr_ns

ROOT = Path(__file__).resolve().parents[2]
WLK = ROOT / "vendor/wasmer-next/wlk"


def trial(package, test, *, integration=None, workspace=None, **variables):
    target = ['--test', integration] if integration else ['--lib']
    command = ["cargo", "+nightly", "test", "--release", "--locked", "-p", package,
               *target, "--", "--exact", test, "--ignored", "--nocapture", "--test-threads=1"]
    env = os.environ.copy()
    for key, value in variables.items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = str(value)
    run = subprocess.run(command, check=False, cwd=workspace or (WLK.parent if integration else WLK), env=env, capture_output=True, text=True, timeout=900)
    if run.returncode or run.stdout.count("WLK_RESULT ") != 1:
        raise RuntimeError(run.stderr[-3000:] + run.stdout[-1500:])
    return json.loads(run.stdout.split("WLK_RESULT ", 1)[1].splitlines()[0])


def distribution(values):
    samples = sorted(values)
    hdr = hdr_ns(samples)
    return {"n": len(samples), "mean": round(statistics.mean(samples), 2),
            **{f"p{p}": samples[math.ceil(len(samples) * p / 100) - 1] for p in (50, 95, 99)},
            "p99.9": hdr["p99.9"], "p99.99": hdr["p99.99"],
            "hdr_significant_digits": hdr["significant_digits"]}


def save(ident, script, before, after, checks, method, *, capability=None, toolchain="+nightly"):
    def sysctl(name):
        return subprocess.check_output(["sysctl", "-n", name], text=True).strip()

    passed = bool(checks) and all(check["passed"] is True for check in checks)
    capabilities = list(capability) if isinstance(capability, (tuple, list)) else [capability or ident]
    record = {
        "schema_version": "1.0.0", "subfeature_id": ident, "capability_ids": capabilities,
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "hardware": {
            "cpu": sysctl("machdep.cpu.brand_string"), "cores": int(sysctl("hw.ncpu")),
            "ram_gb": int(sysctl("hw.memsize")) / (1024 ** 3),
            "os": f"macOS {platform.mac_ver()[0]} {platform.machine()}",
            "compiler": subprocess.check_output(["rustc", toolchain, "-V"], text=True).strip(),
        },
        "reproduce_command": f"python3 {Path(script).resolve().relative_to(ROOT)}",
        "method": method,
        "baseline_metrics": before, "candidate_metrics": after,
        "correctness_checks": checks, "verdict": "PASS" if passed else "FAIL",
    }
    path = ROOT / "records" / ident / "02-experiment-and-benchmark.json"
    path.write_text(json.dumps(record, indent=2) + "\n")
    print(f"{ident} {record['verdict']} · {path}")
    if not passed:
        raise SystemExit(1)


def step_summary(runs):
    return {
        "setup_ns": distribution(r["setup_ns"] for r in runs),
        "first_step_ns": distribution(r["cold"] for r in runs),
        "warm_step_ns": distribution(t for r in runs for t in r["warm"]),
        "verified_steps_per_second": round(sum(len(r["warm"]) for r in runs) * 1e9 / sum(r["elapsed_ns"] for r in runs), 2),
        "median_memory_bytes": {
            stage: {key: statistics.median(r[stage][i] for r in runs)
                    for i, key in enumerate(("ri_phys_footprint", "rss"))}
            for stage in ("start", "live")
        },
    }

def compare_replay(test, steps, operations, expected):
    """Benchmark capture and replay in separate processes with a private tape."""
    def run(path, replay):
        result = trial("wlk-kernel", test, WLK_TAPE=path, WLK_REPLAY="1" if replay else None)
        if (len(result["warm"]) != steps or result["calls"] != (0 if replay else operations)
                or min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0):
            raise ValueError("invalid operation counts or measurement")
        return result

    live, replay = [], []
    files = set()
    with tempfile.TemporaryDirectory() as folder:
        for i in range(5):
            path = Path(folder) / f"{i}.tape"
            live.append(run(path, False))
            files.add((path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest()))
            replay.append(run(path, True))
    hashes = {bytes(r["sha256"]).hex() for r in live + replay}
    before = dict(step_summary(live), invocations=sum(r["calls"] for r in live))
    after = dict(step_summary(replay), invocations=sum(r["calls"] for r in replay))
    checks = [
        {"name": "Replayed bytes", "passed": hashes == {expected},
         "detail": f"The independent digest over the ordered results is {expected}."},
        {"name": "No reissue", "passed": after["invocations"] == 0 and before["invocations"] == 5 * operations,
         "detail": "Every replay reached the end of its tape with zero live operations."},
        {"name": "Deterministic capture", "passed": len(files) == 1,
         "detail": f"Distinct byte counts and file digests across all five tapes were {sorted(files)}."},
    ]
    return before, after, checks
