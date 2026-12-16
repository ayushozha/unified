"""Run isolated Python SDK trials against an installed local wasmer-rl wheel."""

import ctypes
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from time import perf_counter_ns

from measure import save, step_summary

SIZE = 1 << 20
BATCH = 32
COUNT = 257


def footprint():
    counters = (ctypes.c_uint64 * 64)()
    # rusage_info_v2, including the 16-byte UUID before the time counters.
    if ctypes.CDLL(None).proc_pid_rusage(os.getpid(), 2, ctypes.byref(counters)):
        raise OSError("proc_pid_rusage failed")
    return [counters[9], counters[8]]


def child(borrow):
    from wasmer_rl import Program

    start = footprint()
    begin = perf_counter_ns()
    world = Program(f"""(module (memory (export "memory") 16 16)
        (func (export "mark")
            (i32.store8 (i32.const 0) (i32.const 7))
            (i32.store8 (i32.const {SIZE - 1}) (i32.const 9))))""").create()
    world.call("mark")
    image = world.snapshot()
    setup = perf_counter_ns() - begin
    make = memoryview if borrow else bytes
    times, held = [], []
    digest = hashlib.sha256()
    begin = perf_counter_ns()
    for i in range(COUNT):
        before = perf_counter_ns()
        data = make(image)
        times.append(perf_counter_ns() - before)
        if len(data) != SIZE or data[0] != 7 or data[-1] != 9:
            raise ValueError("invalid memory range")
        if borrow and (data.obj is not image or not data.readonly):
            raise ValueError("unexpected exporter")
        if i < BATCH:
            held.append(data)
        digest.update(data)
    duration = perf_counter_ns() - begin
    print(json.dumps(dict(cold=times[0], warm=times[1:], setup_ns=setup,
                          elapsed_ns=duration, start=start, live=footprint(),
                          held=len(held), sha256=digest.hexdigest())))


def run(mode):
    rows = [json.loads(subprocess.check_output(
        [sys.executable, str(Path(__file__).resolve()), mode], text=True, timeout=120))
        for _ in range(5)]
    if any(min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0 or len(r["warm"]) != COUNT - 1
           for r in rows):
        raise ValueError("incomplete trial")
    return dict(step_summary(rows), sha256=sorted({r["sha256"] for r in rows}),
                held=sorted({r["held"] for r in rows}))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        child(sys.argv[1] == "borrow")
    else:
        copied, borrowed = run("copy"), run("borrow")
        digest = hashlib.sha256()
        sample = bytes([7]) + bytes(SIZE - 2) + bytes([9])
        for _ in range(COUNT):
            digest.update(sample)
        save("SDK-01", __file__, copied, borrowed, [
            {"name": "Bytes", "passed": copied["sha256"] == borrowed["sha256"] == [digest.hexdigest()],
             "detail": f"Each process hashed all {COUNT} full guest images, expected {digest.hexdigest()}."},
            {"name": "Pinned exporter", "passed": borrowed["held"] == copied["held"] == [BATCH],
             "detail": "Each borrowed view reported the original checkpoint as its read-only owner."},
        ], f"Run in a clean Python {sys.version.split()[0]} environment with the local wasmer-rl wheel. "
           "Five fresh processes per mode, acquiring a bytes copy or memoryview of one 1 MiB snapshot. "
           "Acquisition latency excludes hashing. Throughput includes full SHA-256 verification. "
           "Keep 32 buffers alive through the final footprint and RSS samples. Process counters "
           "include the interpreter and runtime. Compression is not tracked.")
