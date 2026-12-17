"""Measure what a suspended branch releases and the cost of the next verified call."""

import hashlib
from statistics import median

from live_density import pressure
from measure import WLK, distribution, save, step_summary, trial

TEST = "persistence::suspend::measure::release_and_wake"
LANES = 257
HEAP = 8 * 65536
STAGES = ("before", "awake")


def expected():
    result = hashlib.sha256()
    for seed in range(1, LANES + 1):
        result.update(seed.to_bytes(4, "little"))
        result.update(bytes([seed % 256]) * (HEAP - 4))
    return result.hexdigest()


def run(disk):
    previous = pressure()
    r = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_PARK="1" if disk else None)
    r["page_events"] = {k: x - previous[k] for k, x in pressure().items()}
    if (
        r["files"] != (LANES if disk else 0)
        or (r["bytes"] > 0) != disk
        or len(r["warm"]) != LANES - 1
        or len(r["sleep_ns"]) != LANES
        or len(r["wake_ns"]) != LANES
        or min(*r["start"], *r["before"], *r["live"], *r["awake"], r["cold"], *r["warm"]) <= 0
        or r["elapsed_ns"] != sum(r["warm"])
        or any(wake > turn for wake, turn in zip(r["wake_ns"], [r["cold"], *r["warm"]], strict=True))
    ):
        raise ValueError("missing worlds, invalid counters or incomplete timing")
    return r


def summarize(runs):
    result = step_summary(runs)
    for stage in STAGES:
        result["median_memory_bytes"][stage] = {
            k: median(r[stage][i] for r in runs) for i, k in enumerate(("ri_phys_footprint", "rss"))
        }
    result.update(
        dormant_worlds=LANES,
        memory_per_world=HEAP,
        idle_file_bytes=[r["bytes"] for r in runs],
        files=[r["files"] for r in runs],
        suspend_ns=distribution(x for r in runs for x in r["sleep_ns"]),
        resume_ns=distribution(x for r in runs for x in r["wake_ns"]),
        sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
        trials=[
            {stage: r[stage] for stage in ("start", "before", "live", "awake", "page_events")} for r in runs
        ],
    )
    return result


def main():
    memory, disk = [], []
    for parked in (False, True, True, False, False, True):
        (disk if parked else memory).append(run(parked))
    a, b = summarize(memory), summarize(disk)
    digest = expected()
    save(
        "AGT-03",
        __file__,
        a,
        b,
        [
            {
                "name": "Every committed byte",
                "passed": a["sha256"] == b["sha256"] == [digest],
                "detail": f"Verify the first guest result and hash all {LANES} complete {HEAP}-byte memories against independent Python data after resumption. Expected {digest}.",
            },
            {
                "name": "Temporary ownership",
                "passed": all(n == LANES for n in b["files"]) and not any(a["files"]),
                "detail": "Each suspended world owns one checkpoint. The test requires an empty directory after all handles have been consumed.",
            },
        ],
        "Six fresh macOS release processes, alternating retained and suspended branches in ABBAAB order. Each seeds 257 isolated import-free Wasm worlds. Each touches all eight pages using a repeated byte and a distinct first word. These contents compress easily. Measure a synchronized temporary file per world in a trusted local directory. The idle memory pair is live. File bytes are logical sizes. Resume includes reading the whole archive, restoring the guest and releasing the file. Warm samples cover resumption through the first call for all but the first branch, excluding independent checking and SHA-256. Throughput is based on those same intervals. Thread caches, filesystem pages and concurrent activity may influence the readings. Neither file cache eviction nor a process restart is simulated.",
    )


if __name__ == "__main__":
    main()
