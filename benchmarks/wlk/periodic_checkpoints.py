"""Time periodic publication and compare every saved step with the live episode."""

import hashlib

from live_density import pressure
from measure import WLK, distribution, save, step_summary, trial

TEST = "persistence::periodic::measure::save_due_turns"
COUNT = 4097
INTERVAL = 16


def expected():
    h = hashlib.sha256()
    for turn in range(1, COUNT + 1):
        word = (7 + turn + int(turn == COUNT)).to_bytes(4, "little")
        h.update(word)
    h.update(word + bytes(65536 - 4))
    return h.hexdigest()


def run(automatic):
    before = pressure()
    row = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_PERIODIC="yes" if automatic else None)
    row["pressure"] = {k: v - before[k] for k, v in pressure().items()}
    if (
        len(row["sizes"]) != (COUNT // INTERVAL + 1 if automatic else 0)
        or len(row["warm"]) != COUNT - 1
        or row["elapsed_ns"] != sum(row["warm"])
        or min(row["cold"], *row["warm"], *row["start"], *row["live"], *row["sizes"]) <= 0
    ):
        raise ValueError("Invalid checkpoint or timing count")
    return row


def summarize(rows):
    result = step_summary(rows)
    result.update(
        trace_digests=sorted({bytes(row["sha256"]).hex() for row in rows}),
        scheduled_ns=distribution(
            t for row in rows for n, t in enumerate(row["warm"], 2) if n % INTERVAL == 0 or n == COUNT
        ),
        other_ns=distribution(
            t for row in rows for n, t in enumerate(row["warm"], 2) if n % INTERVAL and n != COUNT
        ),
        verified_saves=sum(len(row["sizes"]) for row in rows),
        total_file_bytes=[sum(row["sizes"]) for row in rows],
        peak_file_bytes=max((v for row in rows for v in row["sizes"]), default=0),
        page_events=[row["pressure"] for row in rows],
    )
    return result


def main():
    off, on = [], []
    for enabled in (False, True, True, False, False, True):
        (on if enabled else off).append(run(enabled))
    a, b = summarize(off), summarize(on)
    digest = expected()
    save(
        "AGT-04",
        __file__,
        a,
        b,
        [
            {
                "name": "All step outputs and final guest memory",
                "passed": a["trace_digests"] == b["trace_digests"] == [digest],
                "detail": f"Match all {COUNT} observations and the final full page against independent Python data. Expected {digest}.",
            },
            {
                "name": "Restore each scheduled and terminal save",
                "passed": a["verified_saves"] == 0 and b["verified_saves"] == 3 * (COUNT // INTERVAL + 1),
                "detail": "Every restore matched the committed world. The next action advanced the restored guest or was rejected after termination. The directory had only one final file.",
            },
        ],
        "Six fresh macOS release processes, ABBAAB. Run the same one-page episode for 4,097 turns using ordinary steps or automatic saves every 16 turns and at termination. Each timed interval covers one step including serialization, file sync and replacement when due. Separate scheduled turns and the other turns on both paths. Checks and restored continuations are outside the timer. The last observation and all guest bytes enter the independent digest. File bytes are logical sizes. Filesystem caches and concurrent processes can affect timing.",
    )


if __name__ == "__main__":
    main()
