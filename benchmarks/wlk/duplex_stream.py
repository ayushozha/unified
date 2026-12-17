"""Compare small writes and packed binary payloads through the same duplex guest stream."""

import hashlib

from live_density import pressure
from measure import WLK, save, step_summary, trial

TEST = "stream::tests::measure::bursts"
COUNT = 4097
SIZE = 64


def expected():
    h = hashlib.sha256()
    for index in range(COUNT):
        h.update(bytes(((index + i) & 255) ^ 1 for i in range(SIZE)))
    return h.hexdigest()


def run(packed):
    counters = pressure()
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_PACKED=1 if packed else None)
    result["pages"] = {k: v - counters[k] for k, v in pressure().items()}
    if (
        result["packed"] is not packed
        or result["width"] != (8 if packed else 1)
        or result["bytes"] != COUNT * SIZE
        or len(result["warm"]) != COUNT - 1
        or min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0
    ):
        raise ValueError("incomplete duplex transfer")
    return result


def summary(runs):
    result = step_summary(runs)
    rate = len(runs) * COUNT * 1e9 / sum(r["elapsed_ns"] for r in runs)
    result.update(
        verified_steps_per_second=round(rate, 2),
        payload_bytes_per_second_each_way=round(rate * SIZE, 2),
        bytes_each_way=len(runs) * COUNT * SIZE,
        sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
        page_events=[r["pages"] for r in runs],
    )
    return result


def main():
    single, packed = [], []
    for flag in (False, True, True, False, False, True):
        (packed if flag else single).append(run(flag))
    before, after = summary(single), summary(packed)
    save(
        "RT-11",
        __file__,
        before,
        after,
        [
            {
                "name": "Every reply and end marker received",
                "passed": before["sha256"] == after["sha256"] == [expected()],
                "detail": "The guest toggled one bit in every input byte. Host validation covered all outputs, ordered digests, and explicit close in both directions.",
            }
        ],
        "Six release workers on macOS ARM64. Each operation sends 64 bytes and reads the entire 64-byte reply on two bounded rings. A guest function processes one word at a time, eight or 64 invocations per burst depending on input chunking. Compare one-byte and eight-byte writes on the same implementation. No network or external client in the timed loop. Warm timings omit the first operation. Throughput includes digest updates. Memory is sampled after the closing handshake while the stores remain alive. Page counters are system-wide.",
    )


if __name__ == "__main__":
    main()
