"""Run an actual local SHA-256 callback and replay its result in a fresh process."""

import hashlib
import tempfile
from pathlib import Path

from measure import save, step_summary, trial

N = 16_384


def run(path, replay):
    result = trial("wlk-kernel", "tests::record::measure_callback",
                   WLK_TAPE=path, WLK_REPLAY="1" if replay else None)
    if (len(result["warm"]) != N or result["calls"] != (0 if replay else N + 1)
            or min(*result["start"], *result["live"], result["elapsed_ns"]) <= 0):
        raise ValueError("invalid callback counts or measurement")
    return result


if __name__ == "__main__":
    live, replay = [], []
    files = set()
    with tempfile.TemporaryDirectory() as folder:
        for i in range(5):
            path = Path(folder) / f"{i}.tape"
            live.append(run(path, False))
            files.add((path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest()))
            replay.append(run(path, True))
    oracle = hashlib.sha256()
    for i in range(N + 1):
        oracle.update(hashlib.sha256(i.to_bytes(8, "little")).digest())
    hashes = {bytes(r["sha256"]).hex() for r in live + replay}
    before = dict(step_summary(live), invocations=sum(r["calls"] for r in live))
    after = dict(step_summary(replay), invocations=sum(r["calls"] for r in replay))
    save("DET-11", __file__, before, after, [
        {"name": "Replayed bytes", "passed": hashes == {oracle.hexdigest()},
         "detail": f"The independent digest over the ordered results is {oracle.hexdigest()}."},
        {"name": "No reissue", "passed": after["invocations"] == 0 and before["invocations"] == 5 * (N + 1),
         "detail": "Every cursor reached the end and the replay process made zero provider calls."},
        {"name": "Deterministic capture", "passed": len(files) == 1,
         "detail": f"Distinct byte counts and file digests across all five tapes were {sorted(files)}."},
    ], "Each of five sequential trials records a local SHA-256 callback and then replays it in a new "
       "process. Replay setup includes reading the file, checking its digest and decoding. Latencies "
       "include request hashing and recording or matching, excluding final export and file writes. "
       "Throughput includes output hashing. Memory is measured before setup and after warm transfers. "
       "Compression is not tracked. These calls incur no remote service latency.")
