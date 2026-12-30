"""Separate saturation throughput and sampled queue delay from actual guest transition times."""

import hashlib

from live_density import pressure
from measure import WLK, distribution, save, step_summary, trial

TEST = "events::tests::measure::continuous"
COUNT = 1 << 20
CALLS = 5001
TARGET = 1_000_000


def digest(first, count, width):
    h = hashlib.sha256()
    for i in range(first, first + count):
        h.update(i.to_bytes(width, "little"))
    return h.hexdigest()


def run(ring):
    events = pressure()
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_RING="1" if ring else None)
    result["page_events"] = {k: v - events[k] for k, v in pressure().items()}
    if (
        result["ring"] is not ring
        or result["count"] != COUNT
        or result["capacity"] != 1024
        or len(result["transit"]) != COUNT // 128
        or len(result["warm"]) != CALLS - 1
        or min(
            *result["start"],
            *result["transport_memory"],
            *result["live"],
            result["transport_ns"],
            result["elapsed_ns"],
        )
        <= 0
    ):
        raise ValueError("partial trial or missing measurements")
    return result


def summarize(runs):
    result = step_summary(runs)
    result.update(
        event_count=COUNT * len(runs),
        guest_step_count=CALLS * len(runs),
        event_ns=distribution(t for r in runs for t in r["transit"]),
        events_per_second=[round(COUNT * 1e9 / r["transport_ns"], 2) for r in runs],
        full_retries=[r["retries"] for r in runs],
        at_drain_bytes=[r["transport_memory"] for r in runs],
        verified_steps_per_second=round(CALLS * len(runs) * 1e9 / sum(r["elapsed_ns"] for r in runs), 2),
        event_sha256=sorted({bytes(r["transport_sha"]).hex() for r in runs}),
        step_sha256=sorted({bytes(r["step_sha"]).hex() for r in runs}),
        system_events=[r["page_events"] for r in runs],
    )
    result["million_events_each_run"] = min(result["events_per_second"]) >= TARGET
    return result


def main():
    locked, ring = [], []
    for enabled in (False, True, True, False, False, True):
        (ring if enabled else locked).append(run(enabled))
    before, after = summarize(locked), summarize(ring)
    save(
        "RT-07",
        __file__,
        before,
        after,
        [
            {
                "name": "All submitted identifiers arrived once in order",
                "passed": before["event_sha256"] == after["event_sha256"] == [digest(0, COUNT, 8)],
                "detail": "Each producer delivered 1,048,576 events to a concurrent receiver. Every event and the independent SHA-256 matched.",
            },
            {
                "name": "Verified guest transitions",
                "passed": before["step_sha256"] == after["step_sha256"] == [digest(1, CALLS, 4)],
                "detail": "Each process completed 5,001 real guest steps, checked every observation, reward, position, identifier and stop flag, then verified the final digest.",
            },
        ],
        "Six macOS ARM64 release processes with a preallocated mutex FIFO or ArrayQueue. Both hold 1,024 events. A dedicated producer and consumer spin on saturation. Event throughput measures submission to final delivery, including checking and hashing. Sample every 128th event before its first enqueue attempt through dequeue. The separate warm_step_ns series measures local enqueue and execution of one guest step on the same thread. Guest throughput includes verification and the first step. Physical footprint and RSS are sampled before setup, after drain and with the live guest. System page events can include other applications.",
    )


if __name__ == "__main__":
    main()
