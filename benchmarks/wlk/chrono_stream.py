"""Compare equivalent native stream continuations from a seeded rebuild and a rewind."""

from measure import save
from omni_trial import measure

TEST = "chronolab::measure_stream"
COUNT = 13

if __name__ == "__main__":
    before = measure(TEST, "rebuild", COUNT)
    after = measure(TEST, "rewind", COUNT, before["sha256"])
    save(
        "RL-12a",
        __file__,
        before,
        after,
        [
            {
                "name": "Complete stream and transaction state",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"All {COUNT} continuations reached turn two with the expected batch size and open transaction. Both paths matched the ordered digest of every table, model, forecast, generator and SQL fingerprint.",
            }
        ],
        "Prepare the pinned wheel mount as described in benchmarks/omniworld/ChronoLab.md. Use two fresh release processes. Each starts with loaded packages in a live CPython interpreter. Time closing and rebuilding the seeded stream or restoring the existing multi-instance snapshot, then advancing one batch. Alternate filtered and unfiltered training. Hashing and validation run outside the timing window. Report the first sample separately. Capture physical footprint and RSS before initialization and after the final continuation. Cache warmness, compression and unrelated application load can affect the timing. No tail guarantee.",
        capability="RL-12",
    )
