"""Measure the cost of collecting Forge call durations on the same vendored engine."""

import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from statistics import median
from time import perf_counter_ns

from measure import ROOT, distribution, save
from wasix_imports import memory

GUEST = ROOT / "benchmarks/forge-1m/guest/forge_arm.wasm"
AGENTS = 16_384
REPEATS = 7


def run(binary, output):
    args = [binary, "--wasm", GUEST, "--agents", str(AGENTS), "--mode", "bench", "--out", output]
    output.unlink(missing_ok=True)
    start = None
    peak = [0, 0]
    begin = perf_counter_ns()
    with subprocess.Popen(args, stdout=subprocess.DEVNULL) as process:
        while process.poll() is None:
            try:
                sample = memory(process.pid)
            except OSError:
                if process.poll() is None:
                    raise
                break
            if min(sample) > 0:
                start = start or sample
                peak = [max(a, b) for a, b in zip(peak, sample)]
            try:
                process.wait(timeout=0.002)
            except subprocess.TimeoutExpired:
                if perf_counter_ns() - begin > 120_000_000_000:
                    process.kill()
                    raise
        if process.returncode or start is None:
            raise ValueError("failed Forge process or missing counters")
    elapsed = perf_counter_ns() - begin
    result = json.loads(output.read_bytes())
    if (
        result["live_concurrent_instances"] != AGENTS
        or not result["oob_bounds_trap_verified"]
        or len(result["checkpoints"]) != 1
        or result["gen0_hash"] != result["final_hash"]
    ):
        raise ValueError("unexpected Forge run")
    return result, start, peak, elapsed


def measure(binary, output, traced):
    digests = set()
    times = []
    starts = []
    peaks = []
    for _ in range(REPEATS):
        row, start, peak, elapsed = run(binary, output)
        times.append(elapsed)
        starts.append(start)
        peaks.append(peak)
        checkpoint = row["checkpoints"][0].copy()
        checkpoint.pop("sweep_sec")
        digests.add(hashlib.sha256(json.dumps(checkpoint, sort_keys=True).encode()).hexdigest())
        if traced:
            groups = row["latency_hdr"]
            episode = groups["gen0_episode"]
            percentiles = [episode[k] for k in ["p50", "p95", "p99", "p99.9", "p99.99", "max"]]
            if (
                episode["n"] != AGENTS
                or episode["unit"] != "ns"
                or any(x is None for x in percentiles)
                or sorted(percentiles) != percentiles
                or groups["compile"]["n"] != 9
                or groups["compile"]["p99.9"] is not None
                or groups["checkpoint_sweep"]["n"] != 1
            ):
                raise ValueError("inconsistent Forge histogram")
        elif "latency_hdr" in row:
            raise ValueError("baseline must predate instrumentation")
    if len(digests) != 1:
        raise ValueError("non-repeatable results")
    metrics = {
        "first_process_ns": times[0],
        "warm_step_ns": distribution(times[1:]),
        "verified_steps_per_second": round(len(times[1:]) * 1e9 / sum(times[1:]), 2),
        "median_memory_bytes": {
            stage: {
                key: median(pair[i] for pair in values) for i, key in enumerate(("ri_phys_footprint", "rss"))
            }
            for stage, values in (("start", starts), ("live", peaks))
        },
    }
    return dict(
        metrics,
        sha256=digests.pop(),
        runtime_label=row["runtime"],
        episode_hdr_last=row.get("latency_hdr", {}).get("gen0_episode"),
    )


def main():
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "run.json"
        before = measure(os.environ["FORGE_BEFORE"], path, False)
        after = measure(os.environ["FORGE_AFTER"], path, True)
    save(
        "RT-15d",
        __file__,
        before,
        after,
        [
            {
                "name": "Identical episode outputs",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"The non-timing fields and guest result hash matched on {REPEATS} runs of {AGENTS} episodes on each path.",
            },
            {
                "name": "Count and quantile order",
                "passed": after["episode_hdr_last"]["n"] == AGENTS,
                "detail": "Every regular sweep had five ordered latency estimates. Shorter compilation and sweep series retained their actual counts.",
            },
        ],
        "Follow the Forge reproduction steps in benchmarks/latency/README.md. Both binaries use the same local Wasmer 8 engine. The baseline label is stale. Each observation is a complete fresh process including setup, the first fleet evaluation, validation and output. First process reported separately. The remaining runs use fresh processes with a warm host cache. Sample each child's physical footprint and RSS every two milliseconds. Live means median sampled peak. Short peaks can be missed. Compression is unknown. No training or version comparison.",
        capability="RT-15",
    )


if __name__ == "__main__":
    main()
