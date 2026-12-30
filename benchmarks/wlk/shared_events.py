"""Deliver bursts between two actual Wasm instances through host callbacks or shared Wasm memory."""

import hashlib

from live_density import pressure
from measure import WLK, save, step_summary, trial

TEST = "ring::tests::measure::send_receive"
OPS = 10_001
WIDTH = 32


def expected():
    ordered = hashlib.sha256()
    for n in range(1, OPS + 1):
        ordered.update((n * WIDTH).to_bytes(8, "little"))
    return ordered.hexdigest()


def run(shared):
    pages = pressure()
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_SHARED_RING=1 if shared else None)
    result["pages"] = {k: v - pages[k] for k, v in pressure().items()}
    if (
        result["shared"] is not shared
        or result["width"] != WIDTH
        or len(result["warm"]) != OPS - 1
        or min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0
    ):
        raise ValueError("incomplete guest transfer")
    return result


def summary(runs):
    result = step_summary(runs)
    rate = len(runs) * OPS * 1e9 / sum(r["elapsed_ns"] for r in runs)
    result.update(
        verified_steps_per_second=round(rate, 2),
        messages_per_second=round(rate * WIDTH, 2),
        messages=len(runs) * OPS * WIDTH,
        sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
        page_events=[r["pages"] for r in runs],
    )
    return result


def main():
    host, shared = [], []
    for flag in (False, True, True, False, False, True):
        (shared if flag else host).append(run(flag))
    before, after = summary(host), summary(shared)
    save(
        "RT-08",
        __file__,
        before,
        after,
        [
            {
                "name": "Complete, ordered, two-word messages",
                "passed": before["sha256"] == after["sha256"] == [expected()],
                "detail": "The sender must enqueue every pair and the receiver must validate each id and its bitwise complement. Both must return the expected position after each burst.",
            }
        ],
        "Six macOS ARM64 processes with two distinct Wasm stores driven on one thread. Each unit includes one producer call for 32 items and one receiver call that validates all pairs. Baseline guest imports call a host ArrayQueue. The candidate binds guest imports to a trusted Wasm module attached to one shared page. Setup includes compilation. Timing excludes the first burst in warm percentiles. Throughput includes every burst and the independent running digest. Multi-threaded handoff is verified separately.",
    )


if __name__ == "__main__":
    main()
