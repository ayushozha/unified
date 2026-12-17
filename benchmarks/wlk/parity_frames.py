"""Verify the same live Wasm episodes from two borrowed buffers, with no file I/O in the timed loop."""

import hashlib

from live_density import pressure
from measure import WLK, save, step_summary, trial

TEST = "parity::frames::tests::measure::compare_inputs"
BATCHES = 1001
EPISODES = 10


def run(binary):
    counters = pressure()
    result = trial("wasmer-world", TEST, workspace=WLK.parent, WORLD_FRAMES=1 if binary else None)
    result["pages"] = {k: v - counters[k] for k, v in pressure().items()}
    if (
        result["binary"] is not binary
        or len(result["warm"]) != BATCHES - 1
        or min(*result["start"], *result["live"], result["bytes"], result["elapsed_ns"]) <= 0
    ):
        raise ValueError("incomplete parity measurements")
    return result


def summary(runs):
    result = step_summary(runs)
    [size] = {r["bytes"] for r in runs}
    result["input_bytes"] = size
    result["verified_steps_per_second"] = round(
        BATCHES * len(runs) * 1e9 / sum(r["elapsed_ns"] for r in runs), 2
    )
    result["episodes_per_second"] = round(EPISODES * result["verified_steps_per_second"], 2)
    result["sha256"] = sorted({bytes(r["sha256"]).hex() for r in runs})
    result["page_events"] = [r["pages"] for r in runs]
    return result


def main():
    text, frames = [], []
    for flag in (False, True, True, False, False, True):
        (frames if flag else text).append(run(flag))
    before, after = summary(text), summary(frames)
    digest = hashlib.sha256()
    for i in range(BATCHES):
        digest.update(bytes([EPISODES, EPISODES - 1, 1, i % EPISODES + 1, 2]))
    save(
        "RT-09",
        __file__,
        before,
        after,
        [
            {
                "name": "Matching failures and episode counts",
                "passed": before["sha256"] == after["sha256"] == [digest.hexdigest()],
                "detail": "Every batch had one deliberate divergence on the second step, rotating through all ten positions. Both transports verified the expected field, position and counts before emitting the result digest.",
            },
            {
                "name": "Exact wire size",
                "passed": after["input_bytes"] == BATCHES * EPISODES * (20 + 2 * 17),
                "detail": "Two packed steps plus a versioned header occupy 54 bytes per episode.",
            },
        ],
        "Six sequential macOS ARM64 release runs. Each operation verifies ten two-step episodes from an already resident byte slice. Precompute both types of input outside the measured loop in separate processes. Each call includes validation, fresh guest resets, real transitions and reporting. Process memory is sampled with the entire input retained. Warm percentiles omit the first call. Throughput includes all operations and verification. System page counters include the rest of the host.",
    )


if __name__ == "__main__":
    main()
