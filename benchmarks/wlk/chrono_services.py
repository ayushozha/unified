"""Create the public incidents outside the guest and verify live branch behavior."""

import json
import os
import subprocess
import sys
from contextlib import contextmanager
from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from measure import ROOT, save
from omni_trial import ENGINE, measure

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chronolab_scenarios import SIZES, scenario
from chronolab_sources import sources

CHECK = "chronolab::services::active_services"
TEST = "chronolab::services::measure_services"
TURNS = 24


def cases():
    selected = {}
    for split, n in SIZES.items():
        for i in range(n):
            case = scenario(split, i)
            if case.service is not None:
                selected.setdefault((case.variant, case.service), case)
    for case in selected.values():
        path = f"/app/{case.service}.py"
        yield {
            "initial": {"settings": case.settings(), "files": sources(case)},
            "edit": [path, sources(replace(case, service=None))[path]],
        }


@contextmanager
def service_cases():
    data = list(cases())
    if len(data) != 9:
        raise ValueError("missing service incident")
    with TemporaryDirectory() as tmp:
        manifest = Path(tmp) / "services.json"
        manifest.write_text(json.dumps(data))
        with patch.dict(os.environ, UNIFIED_SERVICE_CASES=str(manifest)):
            yield


def check_native(test):
    run = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "--locked",
            "--release",
            "--bin",
            "wasmer8-omniworld",
            "--",
            "--ignored",
            "--exact",
            test,
            "--nocapture",
            "--test-threads=1",
        ],
        cwd=ENGINE,
        check=False,
        stdout=subprocess.PIPE,
        text=True,
        timeout=480,
    )
    print(run.stdout, flush=True)
    run.check_returncode()
    if "1 passed;" not in run.stdout or test not in run.stdout:
        raise RuntimeError("missing guest test")


def main():
    with service_cases():
        if sys.argv[1:] == ["--test"]:
            check_native(CHECK)
            return
        before = measure(TEST, "reload", TURNS)
        after = measure(TEST, "cache", TURNS, before["sha256"])
    save(
        "RL-12e",
        __file__,
        before,
        after,
        [
            {
                "name": "Matching branch files, ledger and decisions",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Active results matched for {TURNS} turns. Captured the three final source files, all ledger rows, models, pending claims and rolling frame.",
            }
        ],
        "Use the prepared model and testing wheels. Run two sequential optimized guests. After installing the same repair, time complete active turns that either re-read and validate all three Python files on every turn or keep the validated functions until the next service edit. Each turn includes telemetry, model and business operations. Memory is sampled at entry and after final state checks. The comparison excludes installation, agent inference and pytest. Only 23 warm steps in each process.",
        capability="RL-12",
    )


if __name__ == "__main__":
    main()
