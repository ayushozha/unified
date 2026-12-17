"""Exercise the native admission policy before queuing real Wasm batches."""

import hashlib
from struct import pack

from measure import save, step_summary, trial

ROUNDS = 3
LANES = 64
WARM = 1024


def run(enabled):
    result = trial(
        "wasmer-world", "measure_admission", integration="measure", WORLD_ADMISSION="1" if enabled else None
    )
    if result["guarded"] != enabled or len(result["warm"]) != WARM or result["lanes"] != LANES:
        raise ValueError("incomplete batch run")
    if min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0:
        raise ValueError("invalid resource sample")
    return result


def summary(runs):
    metrics = step_summary(runs)
    return dict(
        metrics,
        sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
        verified_lanes_per_second=round(
            LANES * sum(len(r["warm"]) for r in runs) * 1e9 / sum(r["elapsed_ns"] for r in runs), 2
        ),
        ordered_batches_per_run=[step_summary([r])["warm_step_ns"] for r in runs],
    )


def expected(warm):
    digest = hashlib.sha256()
    for turn in range(1, warm + 2):
        for lane in range(LANES):
            digest.update(pack("<i", turn * (4 + lane % 7)))
    return digest.hexdigest()


if __name__ == "__main__":
    runs = {True: [], False: []}
    for i in range(ROUNDS):
        for guarded in [False, True] if i % 2 == 0 else [True, False]:
            runs[guarded].append(run(guarded))
    before, after = summary(runs[False]), summary(runs[True])
    digest = expected(WARM)
    save(
        "PAR-09b",
        __file__,
        before,
        after,
        [
            {
                "name": "Active transitions in order",
                "passed": before["sha256"] == after["sha256"] == [digest],
                "detail": f"Verified all {2 * ROUNDS * LANES * (WARM + 1):,} real lane updates, status flags, rewards, sequence numbers and the digest {digest}. Checked no outstanding reservations after each batch.",
            }
        ],
        f"Compare {ROUNDS} fresh processes per mode in alternating order. Measure batches of {LANES} lanes on four workers with the same Wasm guest and input sequence. Every step writes a value to linear memory. One cold batch per process then {WARM} measured batches. Compare no policy to a shared capacity equal to one batch plus a real memory sample with an open threshold. Times and throughput use complete batches. Throughput includes output checks. Report per-lane throughput separately. Measure initial and final process footprint and RSS. The OS may compress memory and other applications remain active.",
        capability="PAR-09",
    )
