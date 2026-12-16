"""Summarize only observed RL operations, after each measurement window."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from wlk.latency import hdr_ns  # noqa: E402


def measured_ms(values, expected):
    values = list(values)
    if len(values) != expected:
        raise ValueError("missing or extra task times")
    if any(type(v) not in (float, int) or not 0 <= v < 2**64 / 1_000_000 for v in values):
        raise ValueError("invalid task duration")
    return hdr_ns(round(ms * 1_000_000) for ms in values)


def worker_latencies(workers, expected):
    samples = []
    for worker in workers:
        times = worker["latencies_ms"]
        if len(times) != worker["tasks_measured"] or not times:
            raise ValueError("incomplete worker measurements")
        samples.extend(times)
    return measured_ms(samples, expected)
