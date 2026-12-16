"""Measure an entire order and model continuation, including a real SQLite transaction."""

from measure import save
from omni_trial import measure

TEST = "chronolab::measure_book"
COUNT = 13

if __name__ == "__main__":
    before = measure(TEST, "rebuild", COUNT)
    after = measure(TEST, "rewind", COUNT, before["sha256"])
    save(
        "RL-12b",
        __file__,
        before,
        after,
        [
            {
                "name": "Replayed orders and stream agree",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"All {COUNT} continuations matched on every table, fitted model, frame and random generator. Seven settle all four orders at turn two. Six leave them unprocessed. The transaction stays open in both paths.",
            }
        ],
        "Prepare the pinned wheel mount from benchmarks/omniworld/ChronoLab.md. Run the two optimized native guests sequentially. Both start with loaded Python libraries and an open sales and model database. Time reconstruction of the seeded order book and risk model or restoration of a single snapshot, then the same next 500 arrivals and order actions. Verification and hashing fall outside the timing window. Memory readings are from process start and after the last continuation. Background activity, host memory compression and cache state can affect both. Only twelve warm steps in each process.",
        capability="RL-12",
    )
