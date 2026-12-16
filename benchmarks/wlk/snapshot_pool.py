"""Compare a rolling window of compact snapshots and preallocated memory regions."""

import os
from unittest.mock import patch

from live_density import pressure
from measure import save
from omni_trial import measure

TEST = "snapshot_pool::snapshot_window"
COUNT = 10_001


def run(mode, expected=None):
    start = pressure()
    with patch.dict(os.environ, UNIFIED_SNAPSHOT_COUNT=str(COUNT)):
        result = measure(TEST, mode, COUNT, expected)
    result["system_page_events"] = {key: value - start[key] for key, value in pressure().items()}
    return result


if __name__ == "__main__":
    before = run("fresh")
    after = run("pool", before["sha256"])
    save(
        "RT-03",
        __file__,
        before,
        after,
        [
            {
                "name": "Unchanged live replicas and identical snapshot stream",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"{COUNT} complete 1 MiB comparisons per path. Each snapshot was rehashed before retirement. The pooled path used exactly eight distinct addresses and reported busy with every slot held.",
            }
        ],
        "Two sequential native release processes. Hold eight immutable snapshots at steady state and change one of sixteen Wasm pages before each capture. The timer covers release of the oldest handle and capture of the current memory. Setup includes working memory and pool reservations. Outside the timer compare the entire captured prefix to the source, then check the full SHA-256 on retirement. Final memory sampled with all eight snapshots held. System page events include other applications. Does not time world metadata capture, page mutation, verification or guest code.",
        capability="RT-03",
    )
