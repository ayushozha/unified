"""Verify monotonic event spans and measure the cost of optional instrumentation."""

from event_ingestion import digest
from live_density import pressure
from measure import WLK, distribution, save, step_summary, trial

TEST = "events::timing::tests::measure::record"
COUNT = 10_001


def run(timed):
    pages = pressure()
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_TIMESTAMP=1 if timed else None)
    result["pages"] = {k: v - pages[k] for k, v in pressure().items()}
    if (
        result["timed"] is not timed
        or len(result["warm"]) != COUNT - 1
        or len(result["spans"]) != (COUNT if timed else 0)
        or min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0
    ):
        raise ValueError("incomplete event sample")
    last = 0
    for arrival, start, finish in result["spans"]:
        if not last <= arrival <= start <= finish:
            raise ValueError("reversed clock or overlapping serial operations")
        last = finish
    return result


def summary(runs):
    result = step_summary(runs)
    result["verified_steps_per_second"] = round(
        len(runs) * COUNT * 1e9 / sum(r["elapsed_ns"] for r in runs), 2
    )
    result["sha256"] = sorted({bytes(r["sha256"]).hex() for r in runs})
    result["page_events"] = [r["pages"] for r in runs]
    spans = [s for r in runs for s in r["spans"]]
    if spans:
        result["wait_ns"] = distribution(b - a for a, b, _ in spans)
        result["service_ns"] = distribution(c - b for _, b, c in spans)
        result["end_to_end_ns"] = distribution(c - a for a, _, c in spans)
    return result


def main():
    plain, timed = [], []
    for enabled in (False, True, True, False, True, False):
        (timed if enabled else plain).append(run(enabled))
    before, after = summary(plain), summary(timed)
    save(
        "RT-10",
        __file__,
        before,
        after,
        [
            {
                "name": "Matching guest results",
                "passed": before["sha256"] == after["sha256"] == [digest(1, COUNT, 4)],
                "detail": "Each worker checked command IDs, responses, score, termination and counters for every step, then checked the ordered SHA-256 independently.",
            },
            {
                "name": "Chronological timestamps for every instrumented event",
                "passed": after["end_to_end_ns"]["n"] == COUNT * len(timed),
                "detail": "Arrival, service start and completion were ordered and adjacent intervals summed to the total for each event.",
            },
        ],
        "Six release runs on macOS ARM64, three per mode. One local thread, one outstanding guest step. An external monotonic clock times queue push, pop and Wasm transaction in both modes. Additional span checks occur after individual timing and inside throughput. Warm timings exclude the first call. Derived spans include all calls. These readings characterize overhead with no contention. Nanosecond units do not imply nanosecond resolution.",
    )


if __name__ == "__main__":
    main()
