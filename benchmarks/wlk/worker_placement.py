"""Compare default and explicit macOS worker QoS with a fixed admission guard."""

from measure import save, trial
from pool_admission import LANES, expected, summary

WARM = 5000


def run(enabled):
    result = trial(
        "wasmer-world",
        "measure_placement",
        integration="measure",
        WORLD_USER_INITIATED="1" if enabled else None,
    )
    if (
        result["placed"] != enabled
        or not result["guarded"]
        or len(result["warm"]) != WARM
        or result["lanes"] != LANES
    ):
        raise ValueError("unexpected scheduling policy or count")
    if min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0:
        raise ValueError("missing resource counters")
    return result


def main():
    default, explicit = [], []
    for configured in (False, True, True, False):
        (explicit if configured else default).append(run(configured))
    before, after = summary(default), summary(explicit)
    digest = expected(WARM)
    checks = [
        {
            "name": "Ordered lane updates",
            "passed": before["sha256"] == after["sha256"] == [digest],
            "detail": f"Check the counters, observations, rewards, termination flags and admission release for {4 * LANES * (WARM + 1):,} transitions. Expected per-run SHA-256 is {digest}.",
        },
        {
            "name": "Complete scheduling runs",
            "passed": all(r["placed"] for r in explicit) and not any(r["placed"] for r in default),
            "detail": "Pool construction must confirm each requested macOS thread class before any guest work.",
        },
    ]
    save(
        "RT-04",
        __file__,
        before,
        after,
        checks,
        "Four fresh processes in default, explicit, explicit, default order. Four native threads and 64 live Wasm lanes per batch. One cold and 5,000 warm batches per process. Use the same process memory and lane guard. Compare inherited scheduling with explicit macOS user-initiated quality of service. This measures a scheduling request, not exclusive CPUs. Linux binding is tested separately. Throughput includes output checks and hashing. No speed target in the correctness verdict.",
    )


if __name__ == "__main__":
    main()
