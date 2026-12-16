"""Measure complete, independent SandboxFusion jobs and check all response fields used for scoring."""

import hashlib
import json
import os
from pathlib import Path
from time import perf_counter_ns

from measure import step_summary
from python_world import footprint
from sandbox_fusion import RunCodeRequest
from wasmer_rl.sandbox_fusion import PythonRunner

DIGEST = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
COUNT = 5


def load():
    path = Path(os.environ["WASMER_TEST_FILES"]) / "examples/python--python@3.13.5.webc"
    data = path.read_bytes()
    return data, PythonRunner(data, DIGEST)


def trial(call):
    start = footprint()
    before = perf_counter_ns()
    digest = hashlib.sha256()
    samples = []
    for i in range(COUNT):
        request = RunCodeRequest(
            language="python", code="n = int(input()); print(n*n + 3)", stdin=f"{i}\n", run_timeout=45
        )
        begin = perf_counter_ns()
        result = call(request)
        samples.append(perf_counter_ns() - begin)
        if result != (0, f"{i * i + 3}\n", ""):
            raise ValueError("invalid response")
        digest.update(json.dumps(result).encode())
    return dict(
        step_summary(
            [
                {
                    "start": start,
                    "live": footprint(),
                    "setup_ns": perf_counter_ns() - before - sum(samples),
                    "cold": samples[0],
                    "warm": samples[1:],
                    "elapsed_ns": sum(samples[1:]),
                }
            ]
        ),
        sha256=digest.hexdigest(),
    )


def checked(result):
    if (
        result.status != "Success"
        or result.run_result.status != "Finished"
        or result.compile_result is not None
    ):
        raise ValueError("unexpected SandboxFusion status")
    report = result.run_result
    return report.return_code, report.stdout, report.stderr
