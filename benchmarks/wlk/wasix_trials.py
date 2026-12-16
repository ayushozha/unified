"""Verify every result from guest-timed Python trials against an independent reference."""

import hashlib
import json
import os
import sys
from time import perf_counter_ns

from measure import ROOT, step_summary
from python_world import footprint

IMAGES = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))
from wasix_image import python_image


def image(bundle, *, timeout_ms=120_000):
    return python_image(
        bundle, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"], timeout_ms=timeout_ms
    )


def trial(run, source, payload, expected):
    start = footprint()
    begin = perf_counter_ns()
    samples, actual = json.loads(run(source, payload))
    elapsed = perf_counter_ns() - begin
    if len(samples) != len(expected) or len(samples) < 2 or min(samples) <= 0 or sum(samples) > elapsed:
        raise ValueError("invalid guest timing or sample count")
    data = json.dumps(actual, sort_keys=True, allow_nan=False)
    if data != json.dumps(expected, sort_keys=True, allow_nan=False):
        raise ValueError("unexpected guest results")
    row = {
        "start": start,
        "live": footprint(),
        "setup_ns": elapsed - sum(samples),
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
    }
    return dict(step_summary([row]), sha256=hashlib.sha256(data.encode()).hexdigest())
