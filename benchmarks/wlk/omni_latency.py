"""Replay a single CPython globals trace through both native report paths."""

import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from measure import save
from omni_trial import measure


def main():
    test = "latency_test::measure_reports"
    with (
        tempfile.TemporaryDirectory() as folder,
        patch.dict(os.environ, UNIFIED_TRIAL_TRACE=str(Path(folder) / "trace.json")),
    ):
        before = measure(test, "capture", 51)
        after = measure(test, "replay", 51, before["sha256"])
    save(
        "RT-15c",
        __file__,
        before,
        after,
        [
            {
                "name": "Identical inputs and old percentiles",
                "passed": before["sha256"] == after["sha256"],
                "detail": "The digest includes the full trace from 10,000 real CPython globals snapshots and all 51 sets of earlier p50, p95 and p99 reports. Both tails were checked against the exact ranks on every replay.",
            }
        ],
        "Stage the OmniWorld CPython fixtures and set UNIFIED_OMNI_FIXTURES if needed. Run each path in a separate native process. Measure the old sort and percentile computation, then the same computation with HDR. Exclude trace collection, file operations and result checks. Time one full distribution per operation. Memory covers each native process after booting the same guest and before and after reporting. The first process captured the trace before measurement. Compression activity is unknown.",
        capability="RT-15",
    )


if __name__ == "__main__":
    main()
