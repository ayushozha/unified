"""Measure byte-preserving calls in the pinned OmniWorld CPython interpreter."""

import hashlib

from measure import save
from omni_trial import measure

COUNT, SIZE = 257, 512
TEST = "py_vm::exchange::tests::measure_bytes"


if __name__ == "__main__":
    expected = hashlib.sha256()
    for i in range(COUNT):
        expected.update(bytes((i + j) % 256 for j in reversed(range(SIZE))))
    before, after = [measure(TEST, mode, COUNT, expected.hexdigest()) for mode in ("text", "direct")]
    save(
        "PAR-05a",
        __file__,
        before,
        after,
        [
            {
                "name": "Reversed binary frames",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Each interpreter verified {COUNT} reversed {SIZE}-byte outputs and matched an independent digest.",
            }
        ],
        "Prepare the OmniWorld CPython fixtures and set UNIFIED_OMNI_FIXTURES if outside the repository. "
        "Each release test starts a new process. The text mode uses hexadecimal input and output through "
        "PyRun_SimpleString and stdout. The direct mode creates a Python bytes argument and reads the "
        "returned bytes through guest linear memory. Include conversion and parsing costs. "
        "Warm timings exclude the first call and verification. Record host physical footprint and RSS "
        "at process test entry and at the end. Compression and peak usage were not measured. "
        "This benchmarks opaque byte transport only. The numerical rollout needs its own comparison.",
        capability="PAR-05",
    )
