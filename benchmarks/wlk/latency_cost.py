"""Measure reporting cost after collecting the inputs from real Wasmer turns."""

import hashlib
import json
import math
import statistics
from time import perf_counter_ns

from latency import binary
from measure import ROOT, distribution, save, step_summary
from python_world import footprint
from wasmer_rl import World

SOURCE = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 20_000
REPEATS = 11


def exact(values):
    samples = sorted(values)
    return {
        "n": len(samples),
        "mean": round(statistics.mean(samples), 2),
        **{f"p{p}": samples[math.ceil(len(samples) * p / 100) - 1] for p in (50, 95, 99)},
    }


def measure(values, report, expected):
    start = footprint()
    t = perf_counter_ns()
    if report is distribution:
        binary()
    setup = perf_counter_ns() - t
    times = []
    digest = hashlib.sha256()
    for _ in range(REPEATS):
        t = perf_counter_ns()
        row = report(values)
        times.append(perf_counter_ns() - t)
        common = {k: row[k] for k in expected}
        if common != expected:
            raise ValueError("existing aggregations changed")
        digest.update(json.dumps(common).encode())
    summary = step_summary(
        [
            {
                "start": start,
                "live": footprint(),
                "setup_ns": setup,
                "cold": times[0],
                "warm": times[1:],
                "elapsed_ns": sum(times[1:]),
            }
        ]
    )
    return dict(summary, sha256=digest.hexdigest(), turns_ns=row)


def main():
    world = World.create(SOURCE.read_bytes())
    world.reset(seed=0)
    times = []
    for i in range(COUNT):
        t = perf_counter_ns()
        value, reward, terminal, truncated, _ = world.step(1)
        times.append(perf_counter_ns() - t)
        if value != i + 1 or reward != 1 or terminal or truncated:
            raise ValueError("invalid input trace")
    expected = exact(times)
    # Prebuild before measuring either postprocessor, so setup never includes a compiler.
    binary()
    before = measure(times, exact, expected)
    after = measure(times, distribution, expected)
    ordered = sorted(times)
    tails = {key: ordered[COUNT - COUNT // den - 1] for key, den in (("p99.9", 1000), ("p99.99", 10000))}
    save(
        "RT-15a",
        __file__,
        before,
        after,
        [
            {
                "name": "Exact aggregates preserved",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"All {REPEATS} summaries of {COUNT} verified steps per path matched on count, mean and p50/p95/p99.",
            },
            {
                "name": "HDR precision",
                "passed": all(n <= after["turns_ns"][k] <= n * 1.001 for k, n in tails.items()),
                "detail": f"Compared with the exact ranks in ns {tails}.",
            },
        ],
        "Use the release SDK on macOS. Generate a single real trace and validate every turn before comparing "
        "the original exact reporting algorithm to exact plus HDR with the same input. Each timed operation "
        "summarizes the entire trace. Exclude compilation of the shared helper. The additional Python to Rust "
        "process and JSON cost is included. Host memory covers the parent only. Child peaks and compression "
        "were not measured.",
        capability="RT-15",
    )


if __name__ == "__main__":
    main()
