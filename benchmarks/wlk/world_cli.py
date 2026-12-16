"""Verify actual Wasmer CLI timing reports starting from seed and from disk."""

import ctypes
import hashlib
import json
import os
from pathlib import Path
from statistics import median
from subprocess import Popen, PIPE, TimeoutExpired, run
from tempfile import TemporaryDirectory
from time import perf_counter_ns

from measure import ROOT, distribution, save

WORKSPACE = ROOT / "vendor/wasmer-next"
MODULE = WORKSPACE / "lib/sdk/world/tests/fixtures/episode.wat"
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", WORKSPACE / "target")) / "debug/wasmer"
STEPS = 1001
REPEATS = 7


def execute(source, *, steps=STEPS):
    command = [BINARY, "world", "bench", MODULE, "--action", "1", "--iterations", str(steps), *source]
    counters = (ctypes.c_uint64 * 64)()
    usage = ctypes.CDLL(None).proc_pid_rusage
    peak = [0, 0]
    start = perf_counter_ns()
    with Popen(command, stdout=PIPE) as process:
        while process.poll() is None:
            if not usage(process.pid, 2, ctypes.byref(counters)):
                peak = [max(peak[0], counters[9]), max(peak[1], counters[8])]
            try:
                process.wait(timeout=0.002)
            except TimeoutExpired:
                pass
        if process.returncode:
            raise RuntimeError(f"native command failed with status {process.returncode}")
        output = json.load(process.stdout)
    elapsed = perf_counter_ns() - start
    if output["verified"] != steps or min(peak) <= 0:
        raise ValueError("missing verified steps or memory samples")
    return output, peak, elapsed


def digest(r):
    return hashlib.sha256(json.dumps(r, sort_keys=True).encode()).hexdigest()


def measure(source):
    rows = [execute(source) for _ in range(REPEATS)]
    return dict(
        sha256=sorted({digest(r["result"]) for r, _, _ in rows}),
        verified_steps_per_second=median(r["steps_per_second"] for r, _, _ in rows),
        warm_step_ns={p: median(r["rewind_step_ns"][p] for r, _, _ in rows)
                      for p in ("p50", "p95", "p99", "p99_9", "p99_99")},
        median_sampled_peak_bytes={key: median(peak[i] for _, peak, _ in rows)
                                   for i, key in enumerate(("ri_phys_footprint", "rss"))},
        process_ns=distribution(t for _, _, t in rows),
    )


if __name__ == "__main__":
    run(["cargo", "+nightly", "build", "--locked", "-p", "wasmer-cli", "--bin", "wasmer"],
        cwd=WORKSPACE, check=True)
    with TemporaryDirectory() as folder:
        path = Path(folder) / "seed.wchk"
        run([BINARY, "world", "snapshot", MODULE, path, "--seed", "42"], check=True)
        before = measure(["--seed", "42"])
        after = measure(["--restore", path])
    expected = digest(dict(observation=43, reward=1.0, terminated=False, truncated=False, step=1))
    save("SDK-17", __file__, before, after, [
        {"name": "Repeated step output", "passed": before["sha256"] == after["sha256"] == [expected],
         "detail": f"Every invocation must check {STEPS} warm steps and report result SHA-256 {expected}."},
    ], f"Compare seeded and restored CLI starts with {REPEATS} debug processes each. "
       "Each measures warm rewind and step latency separately from setup. Process time includes startup. "
       "Median of process percentile reports. Sample physical footprint and RSS about every 2 ms. "
       "Short peaks may be missed. Compression is not tracked.")
