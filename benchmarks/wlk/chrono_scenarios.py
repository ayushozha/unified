"""Check isolated resets against fresh episode objects for every public configuration."""

import json
import os
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from measure import ROOT, save
from omni_trial import measure

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chronolab_scenarios import SIZES, scenario

TEST = "chronolab::scenarios::measure_scenarios"


def run():
    cases = [scenario(split, i).settings() for split, count in SIZES.items() for i in range(count)]
    turns = sum(case["horizon"] for case in cases)
    with TemporaryDirectory() as tmp:
        manifest = Path(tmp) / "worlds.jsonl"
        manifest.write_text("".join(json.dumps(row, sort_keys=True) + "\n" for row in cases))
        with patch.dict(os.environ, UNIFIED_CASES=str(manifest)):
            before = measure(TEST, "close", len(cases))
            after = measure(TEST, "rewind", len(cases), before["sha256"])
    save(
        "RL-12d",
        __file__,
        before,
        after,
        [
            {
                "name": "Distinct complete trajectories and matching final states",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"{len(cases)} unique episodes and {turns} active turns per process. Compared every observation and action outcome, all accounting rows, outstanding claims, fitted estimator state, frame, random state and open transaction.",
            }
        ],
        "Use the pinned guest in ChronoLab.md. Compare constructing and closing each episode in one loaded interpreter against restoring a post-import snapshot before constructing each episode. Both use the same case order and fixed action sequence, including a settlement on turn two. Durations include episode creation, all four to eight actions, digest generation and closing the database. Each sample is a whole episode. The training and evaluation configurations exercise stability only. No policy is trained, and no service source is graded here.",
        capability="RL-12",
    )


if __name__ == "__main__":
    run()
