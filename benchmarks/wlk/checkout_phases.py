"""Measure WASIX checkout and feed costs with two unzipped release wheels on macOS.

Set WASMER_TEST_FILES to the verified fixture directory. Run with the baseline
and candidate wheel roots as arguments. The four children run sequentially.
"""

import gc
import hashlib
import json
import math
import os
import statistics
import subprocess
import sys
import threading
import weakref
from pathlib import Path
from time import perf_counter_ns as now

from python_world import footprint

ROUNDS = 16
FEEDS = 5
FIRST = """import sys, os
assert sys.platform == 'wasix'
assert 'saved' not in globals()
assert not os.path.exists('/workspace/value')
saved = str(token)
with open('/workspace/value', 'w') as f:
    f.write(saved)
saved"""
ADVANCE = """with open('/workspace/value') as f:
    value=f.read()
assert saved==value
int(value)+step"""


def one(client, idx):
    start = now()
    with client.checkout() as session:
        ready = now()
        ref = weakref.ref(session)
        assert session.feed_run(FIRST, inputs={"token": idx}) == str(idx)
        seeded = now()
        values = []
        for j in range(FEEDS):
            before = now()
            got = session.feed_run(ADVANCE, inputs={"step": j})
            values.append(now() - before)
            assert got == idx + j
        written = now()
    stop = now()
    return ref, dict(open=ready-start, seed=seeded-ready, feed=values, close=stop-written, all=stop-start)


def state():
    return dict(mem=footprint(), workers=threading.active_count(), fds=len(os.listdir("/dev/fd")))


def manifest(root):
    package = root / "wasmer_rl"
    native, = package.glob("_native*.so")
    files = {}
    for path in [native, *sorted(package.glob("*.py"))]:
        with path.open("rb") as handle:
            files[path.name] = hashlib.file_digest(handle, "sha256").hexdigest()
    return files


def child(root):
    from wasmer_rl import _native, monty

    assert Path(_native.__file__).resolve().parent == root / "wasmer_rl"
    assert Path(monty.__file__).resolve().parent == root / "wasmer_rl"
    hashes = manifest(root)
    initial = state()
    before = subprocess.check_output(["vm_stat"], text=True)
    records = []
    with monty.Monty(request_timeout=60) as client:
        owner = weakref.ref(client._sessions) if hasattr(client, "_sessions") else None
        for i in range(ROUNDS):
            ref, obs = one(client, i)
            gc.collect()
            assert ref() is None
            obs.update(state())
            assert obs["workers"] == initial["workers"]
            records.append(obs)
    del client
    gc.collect()
    assert owner is None or owner() is None
    final = state()
    assert final["workers"] == initial["workers"] and final["fds"] == initial["fds"]
    after = subprocess.check_output(["vm_stat"], text=True)
    return dict(initial=initial, final=final, hashes=hashes, records=records, vm_stat=[before, after])


def summarize(runs):
    summary = {}
    for field in ("open", "seed", "feed", "close", "all"):
        samples = sorted(
            value
            for run in runs
            for row in run["records"][1:]
            for value in (row[field] if field == "feed" else [row[field]])
        )
        summary[field] = dict(
            n=len(samples),
            mean=statistics.mean(samples),
            p50=statistics.median(samples),
            p95=samples[math.ceil(len(samples) * 0.95) - 1],
            p99=samples[math.ceil(len(samples) * 0.99) - 1],
            per_second=1e9 / statistics.mean(samples),
        )
    return summary


def measure(baseline, candidate):
    inputs = dict(baseline=baseline, candidate=candidate)
    expected = {key: manifest(root) for key, root in inputs.items()}
    assert expected["baseline"] != expected["candidate"]
    runs = {key: [] for key in inputs}
    for order in (reversed(inputs), inputs):
        for key in order:
            env = dict(os.environ, PYTHONPATH=str(inputs[key]), PYTHONNOUSERSITE="1")
            command = [sys.executable, "-B", __file__, "--child", str(inputs[key])]
            row = json.loads(subprocess.check_output(command, env=env, text=True))
            assert row["hashes"] == expected[key]
            runs[key].append(row)
    return dict(
        inputs_sha256=[hashlib.sha256(code.encode()).hexdigest() for code in (FIRST, ADVANCE)],
        memory_bytes=["ri_phys_footprint", "rss"],
        warm_ns={key: summarize(rows) for key, rows in runs.items()},
        runs=runs,
    )


if __name__ == "__main__":
    if sys.platform != "darwin" or not __debug__ or len(sys.argv) != 3:
        raise SystemExit("Run on macOS with assertions and the two unzipped wheel directories")
    arg, last = sys.argv[1:]
    if arg == "--child":
        print(json.dumps(child(Path(last))))
    else:
        print(json.dumps(measure(Path(arg).resolve(), Path(last).resolve()), indent=2))
