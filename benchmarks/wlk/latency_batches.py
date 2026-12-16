"""Verify pooled reporting using independently checked Wasmer turns."""

import statistics
import sys
from time import perf_counter_ns

from latency_cost import REPEATS, SOURCE, measure
from measure import ROOT, save
from wasmer_rl import World

sys.path.insert(0, str(ROOT / "benchmarks" / "rl-bench"))
from task_latency import worker_latencies

TASKS = 4096
WORKERS = 8


def previous(workers):
    return {
        "p50_task_ms": round(statistics.median(w["p50_ms"] for w in workers), 3),
        "p99_task_ms": round(max(w["p99_ms"] for w in workers), 2),
        "slowest_straggler_ms": round(max(w["max_ms"] for w in workers), 2),
    }


def current(workers):
    return dict(previous(workers), task_latency_hdr=worker_latencies(workers, TASKS))


def main():
    workers = []
    for seed in range(WORKERS):
        world = World.create(SOURCE.read_bytes())
        world.reset(seed=seed)
        times = []
        for i in range(TASKS // WORKERS):
            t = perf_counter_ns()
            value, reward, terminal, truncated, _ = world.step(1)
            times.append((perf_counter_ns() - t) / 1e6)
            if value != seed + i + 1 or reward != 1 or terminal or truncated:
                raise ValueError("invalid guest transition")
        times.sort()
        workers.append(
            {
                "latencies_ms": times,
                "tasks_measured": len(times),
                "p50_ms": times[len(times) // 2],
                "p99_ms": times[int(len(times) * 0.99)],
                "max_ms": times[-1],
            }
        )
    current(workers)
    expected = previous(workers)
    before = measure(workers, previous, expected)
    after = measure(workers, current, expected)
    pooled = sorted(round(v * 1e6) for w in workers for v in w["latencies_ms"])
    exact = pooled[-1 - TASKS // 1000]
    hdr = after["turns_ns"]["task_latency_hdr"]
    save(
        "RT-15b",
        __file__,
        before,
        after,
        [
            {
                "name": "Preserve every original summary",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"All {REPEATS} reports had identical historical fields.",
            },
            {
                "name": "Pool completed work",
                "passed": hdr["n"] == TASKS
                and hdr["max"] == pooled[-1]
                and hdr["p99.99"] is None
                and exact <= hdr["p99.9"] <= exact * 1.001,
                "detail": f"Measured {TASKS} verified guest steps in {WORKERS} groups. Exact p99.9 was {exact} ns.",
            },
        ],
        "Use the release SDK on macOS. Generate eight groups of real Wasmer step durations sequentially. Compare the existing worker summary calculation and that calculation plus raw pooling on the same inputs. Each timed operation is a complete report. Exclude helper compilation, original guest work and worker transport. Physical memory and RSS cover only the parent. Compression was not measured.",
        capability="RT-15",
    )


if __name__ == "__main__":
    main()
