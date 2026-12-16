"""Compare the saved binary step trace with scoped linear-memory guards."""

import json

from measure import ROOT, save
from omni_steps import COUNT, TEST
from omni_trial import measure

if __name__ == "__main__":
    record = json.loads((ROOT / "records/PAR-05/02-experiment-and-benchmark.json").read_text())
    before = record["candidate_metrics"]
    if record["verdict"] != "PASS" or before["warm_step_ns"]["n"] != COUNT - 1:
        raise ValueError("invalid reference trace")
    after = measure(TEST, "record", COUNT, before["sha256"])
    save(
        "CI-04",
        __file__,
        before,
        after,
        [
            {
                "name": "All simulation results and terminal states",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Checked {COUNT} turns, eight fingerprints and transaction flags against PAR-05.",
            }
        ],
        "Run on the private fixtures in benchmarks/wlk/omni_bytes.md. The baseline is the recorded "
        "PAR-05 binary candidate measured before the access guard changed. Repeat the identical eight "
        "episode release test with the guarded host. Timing includes CPython and SQLite. Reset, hashing "
        "and setup are excluded. The runs occurred at different times and are unsuitable for attributing "
        "small timing changes. Initial and final memory are process samples. Peak usage and compression "
        "are unmeasured.",
        capability="PAR-05",
    )
