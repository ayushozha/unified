"""Compare end-to-end active slot costs with fixed numbers of Python worlds."""

import json
import os
import resource
import subprocess
from time import perf_counter

from measure import save
from omni_trial import ENGINE

WORLDS = 4096
ROUNDS = 3
# Vary order between repetitions to expose thermal or background-load drift.
SCHEDULE = (1, 16, 4, 8, 2, 16, 8, 4, 2, 1, 2, 4, 8, 16, 1)


def binary():
    build = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "--locked",
            "--release",
            "--no-run",
            "--bin",
            "wasmer8-omniworld",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ENGINE,
        check=True,
        capture_output=True,
        text=True,
        timeout=1800,
    )
    binaries = [
        artifact["executable"]
        for line in build.stdout.splitlines()
        if (artifact := json.loads(line)).get("executable") and artifact["profile"]["test"]
    ]
    if len(binaries) != 1:
        raise RuntimeError("expected one optimized OmniWorld test executable")
    return binaries[0]


def pressure():
    lines = subprocess.check_output(["vm_stat"], text=True).splitlines()
    keys = {"Compressions", "Decompressions", "Swapins", "Swapouts"}
    return {
        key: int(value.strip().rstrip("."))
        for line in lines
        if ":" in line
        for key, value in [line.split(":", 1)]
        if key in keys
    }


def trial(executable, workers, count=WORLDS, *, arrivals=None):
    env = {**os.environ, "UNIFIED_WORKERS": str(workers), "UNIFIED_WORLDS": str(count)}
    key = "UNIFIED_ARRIVALS_PER_SECOND"
    env.pop(key, None)
    windows = ROUNDS
    if arrivals is not None:
        if type(arrivals) is not int or not 1 <= arrivals < (1 << 32):
            raise ValueError("expected positive integer arrivals per second")
        env[key] = str(arrivals)
        windows = 1
    before = pressure()
    load = os.getloadavg()
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    t = perf_counter()
    result = subprocess.run(
        [
            executable,
            "--ignored",
            "--exact",
            "live_load::tests::measure_density",
            "--test-threads=1",
            "--nocapture",
        ],
        env=env,
        cwd=ENGINE,
        check=False,
        capture_output=True,
        text=True,
        timeout=900,
    )
    seconds = perf_counter() - t
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    if result.returncode or result.stdout.count("LIVE_DENSITY ") != 1 or "1 passed;" not in result.stdout:
        raise RuntimeError(result.stderr[-1800:] + result.stdout[-900:])
    row = json.loads(result.stdout.split("LIVE_DENSITY ", 1)[1].splitlines()[0])
    stages = [row["baseline"], row["standby"], *row["active"], row["released"]]
    if (
        row["worlds"] != count
        or row["workers"] != workers
        or row["verified"] != count * ROUNDS
        or len(row["active"]) != windows
        or len(row["wall_ns"]) != windows
        or row.get("arrivals", {}).get("per_second") != arrivals
        or min(row["fork_ns"], *row["wall_ns"], *(v for pair in stages for v in pair)) <= 0
        or any(row[phase]["n"] != row["verified"] for phase in ("restore", "step", "save", "complete"))
    ):
        raise ValueError("missing operations or memory sample")
    row["load_average_before"] = load
    row["system_page_activity"] = {k: v - before[k] for k, v in pressure().items() if k in before}
    row["total_process_seconds"] = seconds
    row["user_cpu_seconds"] = after.ru_utime - usage.ru_utime
    row["system_cpu_seconds"] = after.ru_stime - usage.ru_stime
    row["verified_steps_per_second"] = round(row["verified"] * 1e9 / sum(row["wall_ns"]), 2)
    row["warm_step_ns"] = row.pop("complete")
    row["memory_per_world_bytes"] = {
        key: {
            label: round((pair[i] - row["baseline"][i]) / count, 2)
            for i, label in enumerate(("ri_phys_footprint", "rss"))
        }
        for key, pair in (("standby", row["standby"]), ("active", row["active"][-1]))
    }
    return row


def write_profile(rows):
    if tuple(r["workers"] for r in rows) != SCHEDULE or any(
        r["worlds"] != WORLDS or r["verified"] != ROUNDS * WORLDS for r in rows
    ):
        raise ValueError("incomplete worker sweep")
    single, parallel = rows[:2]
    parallel = dict(
        parallel,
        sweep=[
            {
                "workers": r["workers"],
                "updates_per_second": r["verified_steps_per_second"],
                "latency_ns": {k: v for k, v in r["warm_step_ns"].items() if k.startswith("p")},
                "baseline_bytes": r["baseline"],
                "active_bytes": r["active"][-1],
                "standby_bytes": r["standby"],
                "load_1min": r["load_average_before"][0],
                "system_pages": r["system_page_activity"],
                "fork_ns": r["fork_ns"],
                "elapsed_s": r["total_process_seconds"],
                "cpu_s": [r["user_cpu_seconds"], r["system_cpu_seconds"]],
            }
            for r in rows
        ],
    )
    save(
        "INF-09a",
        __file__,
        single,
        parallel,
        [
            {
                "name": "All live transitions and restored states",
                "passed": all(r["sha256"] == single["sha256"] for r in rows),
                "detail": f"Each run verified {ROUNDS * WORLDS:,} steps against an independent serial reference, then reopened all {WORLDS:,} transactions and hashed their ordered 16-character state fingerprints.",
            }
        ],
        "Use benchmarks/omniworld/LiveLoad.md. Run three fresh release processes for each of five worker counts on the same seeded CPython and SQLite workload. The detailed baseline and candidate show the first one and sixteen worker trials. The sweep includes every trial. CPU pairs are user and system seconds. Each sample includes restore, one live step and saving the resulting state. The warm distribution includes the first switch of every worker. Throughput includes synchronization and checking every output. Initial allocation, final transaction checks and digesting are outside the rounds. Memory pairs are physical footprint and RSS in bytes. Per-world values subtract the warm baseline. Page activity and load averages are machine-wide. CPU time includes all process stages. No isolated-core claim.",
        capability="INF-09",
    )


if __name__ == "__main__":
    exe = binary()
    write_profile([trial(exe, n) for n in SCHEDULE])
