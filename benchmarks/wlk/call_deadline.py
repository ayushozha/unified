"""Compare a fixed limit with shorter request deadlines on a timed executor."""

import hashlib
from struct import pack

from measure import save, step_summary, trial

WARM = 10_000
ROUNDS = 3


def run(dynamic):
    result = trial(
        "wasmer-world",
        "measure_deadlines",
        integration="measure",
        WORLD_DYNAMIC_DEADLINE="1" if dynamic else None,
    )
    if result["dynamic"] != dynamic or len(result["warm"]) != WARM:
        raise ValueError("wrong deadline configuration")
    if min(*result["start"], *result["live"], result["elapsed_ns"], *result["warm"]) <= 0:
        raise ValueError("invalid measurement")
    return result


def summary(runs):
    return dict(
        step_summary(runs),
        sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
        runs=[step_summary([r])["warm_step_ns"] for r in runs],
    )


if __name__ == "__main__":
    runs = {True: [], False: []}
    for i in range(ROUNDS):
        for dynamic in [False, True] if i % 2 == 0 else [True, False]:
            runs[dynamic].append(run(dynamic))
    before, after = summary(runs[False]), summary(runs[True])
    digest = hashlib.sha256(b"".join(pack("<i", 3 * i) for i in range(1, WARM + 2))).hexdigest()
    save(
        "RT-06",
        __file__,
        before,
        after,
        [
            {
                "name": "Full sequence of stateful writes",
                "passed": before["sha256"] == after["sha256"] == [digest],
                "detail": f"All {2 * ROUNDS * (WARM + 1):,} transitions advanced the hidden global and guest memory. Checked every return value and complete digest {digest}.",
            }
        ],
        f"Alternate the two deadline policies for {ROUNDS} rounds, starting fresh processes sequentially. Both compile the same guest with a two second execution limit. Compare ordinary calls against calls alternating one second and 250 ms of remaining time. Record one cold call and {WARM:,} warm calls per process through checkpoint publication. Rate includes validation. Final memory covers the live executor and timer thread. These are successful calls on a compressing system. Interruption accuracy on a busy machine is a separate question.",
    )
