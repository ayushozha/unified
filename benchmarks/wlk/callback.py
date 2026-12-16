"""Run an actual local SHA-256 callback and replay its result in a fresh process."""

import hashlib

from measure import compare_replay, save

N = 16_384


if __name__ == "__main__":
    oracle = hashlib.sha256()
    for i in range(N + 1):
        oracle.update(hashlib.sha256(i.to_bytes(8, "little")).digest())
    result = compare_replay("tests::record::measure_callback", N, N + 1, oracle.hexdigest())
    save("DET-11", __file__, *result, "Each of five sequential trials records a local SHA-256 callback and then replays it in a new "
       "process. Replay setup includes reading the file, checking its digest and decoding. Latencies "
       "include request hashing and recording or matching, excluding final export and file writes. "
       "Throughput includes output hashing. Memory is measured before setup and after warm transfers. "
       "Compression is not tracked. These calls incur no remote service latency.")
