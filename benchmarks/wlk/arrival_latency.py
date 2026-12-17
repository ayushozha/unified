"""Measure a constant offered rate. Report delays from the scheduled arrival, even under overload."""

from live_density import ROUNDS, WORLDS, binary, trial
from measure import save

WORKERS = 8
RATES = (500, 1000, 2000, 3000, 4000, 5000)
# Rotate the starting load and direction among fresh processes.
ORDER = RATES + RATES[::-1] + RATES[::2] + RATES[1::2]
LIMITS_MS = (2, 5, 10, 20, 100)


def validate(row, rate):
    arrival = row["arrivals"]
    n = ROUNDS * WORLDS
    if (
        arrival["per_second"] != rate
        or row["workers"] != WORKERS
        or row["worlds"] != WORLDS
        or row["verified"] != n
        or len(row["wall_ns"]) != 1
        or row["wall_ns"][0] < (n - 1) * 10**9 // rate
    ):
        raise ValueError("invalid schedule or count")
    if (
        arrival["wait_ns"] < 0
        or arrival["service_ns"] <= 0
        or arrival["wait_ns"] + arrival["service_ns"] != arrival["response_ns"]
    ):
        raise ValueError("missing component time")
    for sample in (row["warm_step_ns"], arrival["wait"], arrival["response"]):
        values = [sample[k] for k in ("p50", "p95", "p99", "p99.9", "p99.99", "max")]
        if sample["n"] != n or any(type(v) is not int or v < 0 for v in values) or values != sorted(values):
            raise ValueError("missing or unordered latency samples")
    if arrival["response"]["max"] < max(arrival["wait"]["max"], row["warm_step_ns"]["max"]):
        raise ValueError("response omitted queue or service time")
    misses = arrival["misses"]
    if [m["limit_ms"] for m in misses] != list(LIMITS_MS):
        raise ValueError("missing threshold")
    prior = n
    for m in misses:
        if type(m["over"]) is not int or not 0 <= m["over"] <= prior:
            raise ValueError("inconsistent threshold counts")
        if bool(m["over"]) != (arrival["response"]["max"] > m["limit_ms"] * 1_000_000):
            raise ValueError("threshold inconsistent with slowest request")
        prior = m["over"]


def profile(rows):
    if len(rows) != len(ORDER):
        raise ValueError("incomplete arrival sweep")
    for rate, row in zip(ORDER, rows, strict=True):
        validate(row, rate)

    def group(rate):
        return {
            "arrivals_per_second": rate,
            "trials": [r for r in rows if r["arrivals"]["per_second"] == rate],
        }

    save(
        "RT-02a",
        __file__,
        group(RATES[0]),
        dict(group(RATES[-1]), intermediate=[group(rate) for rate in RATES[1:-1]], order=ORDER),
        [
            {
                "name": "Identical terminal states",
                "passed": len({r["sha256"] for r in rows}) == 1,
                "detail": f"All {len(rows)} processes checked {WORLDS} ordered final states each, with the same open transactions and serial reference at every rate.",
            },
            {
                "name": "No omitted requests",
                "passed": all(r["arrivals"]["response"]["n"] == r["verified"] for r in rows),
                "detail": f"Each release process drained all {ROUNDS * WORLDS} scheduled turns. Verify timings, counts, lossless delay attribution and the last scheduled arrival.",
            },
        ],
        "Each run holds 4,096 Python and SQLite worlds over eight workers. Schedule three live turns per world in a single stream, interleaving fixed owners from a common clock. Arrival time stays fixed through delays. Response includes wake-up, worker delay, restore, execution and the retained snapshot. Measure thresholds on raw durations before grouping. Verify results during the stream and fingerprints after the final memory sample. Initialization, scoring and whole-process CPU counters are separate. The first and last offered loads are the detailed baseline and candidate. Intermediate rates and run order are retained. No production target or competitor claim.",
        capability="RT-02",
    )


if __name__ == "__main__":
    exe = binary()
    runs = []
    for rate in ORDER:
        row = trial(exe, WORKERS, arrivals=rate)
        validate(row, rate)
        runs.append(row)
        print(
            rate,
            row["verified_steps_per_second"],
            row["arrivals"]["response"]["p99"],
            row["system_page_activity"],
            flush=True,
        )
    profile(runs)
