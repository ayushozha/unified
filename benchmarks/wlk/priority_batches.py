"""Compare queue-inclusive service time and cost to peers over identical work."""

import hashlib

from measure import WLK, distribution, save, step_summary, trial

TEST = "admission::priority::tests::measure::queued_steps"
LANES = 32
WARM = 500
POOLS = 3


def expected():
    digest = hashlib.sha256()
    for turn in range(1, WARM + 2):
        for action in range(4, 4 + POOLS):
            digest.update((action * turn).to_bytes(4, "little") * LANES)
    return digest.hexdigest()


def run(priority):
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_URGENT="1" if priority else None)
    if (
        result["prioritized"] is not priority
        or len(result["warm"]) != WARM
        or len(result["normal"]) != (POOLS - 1) * WARM
    ):
        raise ValueError("incomplete queue trial")
    if min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0:
        raise RuntimeError("missing runtime counters")
    return result


def summary(runs):
    result = step_summary(runs)
    result["normal_request_ns"] = distribution(t for r in runs for t in r["normal"])
    result["sha256"] = sorted({bytes(r["sha256"]).hex() for r in runs})
    result["transitions_per_second"] = round(
        WARM * len(runs) * POOLS * LANES * 1e9 / sum(r["elapsed_ns"] for r in runs), 2
    )
    return result


def main():
    fifo, priority = [], []
    for enabled in (False, True, True, False):
        (priority if enabled else fifo).append(run(enabled))
    before, after = summary(fifo), summary(priority)
    save(
        "PAR-08",
        __file__,
        before,
        after,
        [
            {
                "name": "Every pool and transition matched the serial expectation",
                "passed": before["sha256"] == after["sha256"] == [expected()],
                "detail": f"Each of {4 * (WARM + 1) * POOLS * LANES:,} steps checks lane observation, reward, counter and flags. SHA-256 for an entire run is {expected()}. The queue and admitted count must drain after every round.",
            }
        ],
        "Four sequential release processes in FIFO, priority, priority, FIFO order. One warm-up and 500 timed rounds per process. Three persistent caller threads each own a 32-lane single-worker Wasm pool. Hold all 32 shared lane permits until the three batches have queued in order, then release. Measure each caller from submission through execution and return, including the controlled wait. Only the final caller changes priority. Warm step latency describes it. Normal latency includes the first two callers. Throughput counts complete rounds with request dispatch, synchronization and verification. Memory sampled before releasing any pool. Compression can affect macOS readings. No tail target assumed.",
    )


if __name__ == "__main__":
    main()
