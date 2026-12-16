"""Measure optional cancellation and the time to stop a live guest after a callback."""

import hashlib
import os
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Event

from measure import distribution, save, step_summary
from python_world import footprint
from wasmer_rl import RpcCancellation, WorldConfig
from wasmer_rl.monty import DIGEST, PACKAGE

ROUNDS = 8
PROGRAM = "result=external_lookup('echo',b'accepted')"


def series(guest, listen):
    start = footprint()
    digest = hashlib.sha256()
    times = []
    begin = time.perf_counter_ns()
    for _ in range(ROUNDS):
        token = RpcCancellation() if listen else None
        before = time.perf_counter_ns()
        report = guest.exec_rpc(PROGRAM, tools={"echo": bytes}, cancel=token)
        times.append(time.perf_counter_ns() - before)
        if report["reason"] != "exited" or report["result"] != b"accepted":
            raise ValueError("unexpected command result")
        digest.update(report["result"] + report["tape"])
    return dict(
        step_summary(
            [
                {
                    "start": start,
                    "live": footprint(),
                    "setup_ns": time.perf_counter_ns() - begin - sum(times),
                    "cold": times[0],
                    "warm": times[1:],
                    "elapsed_ns": sum(times[1:]),
                }
            ]
        ),
        sha256=digest.hexdigest(),
    )


def stop(guest, worker):
    ready = Event()
    token = RpcCancellation()

    def echo(value):
        ready.set()
        return value

    job = worker.submit(
        guest.exec_rpc, PROGRAM + "\nimport time;time.sleep(30)", tools={"echo": echo}, cancel=token
    )
    if not ready.wait(30):
        token.cancel()
        raise RuntimeError("host call was never issued")
    time.sleep(0.025)
    begin = time.perf_counter_ns()
    token.cancel()
    report = job.result(timeout=8)
    duration = time.perf_counter_ns() - begin
    if report["reason"] != "cancelled" or report["result"] is not None:
        raise ValueError("guest did not stop")
    if guest.exec_rpc(PROGRAM, replay=report["tape"])["result"] != b"accepted":
        raise ValueError("lost earlier call")
    return duration


def main():
    package = (Path(os.environ["WASMER_TEST_FILES"]) / PACKAGE).read_bytes()
    if hashlib.sha256(package).hexdigest() != DIGEST:
        raise ValueError("wrong Python package")
    with (
        WorldConfig(timeout_ms=45000).sandbox([package]) as world,
        ThreadPoolExecutor(max_workers=1) as worker,
    ):
        before = series(world, False)
        after = series(world, True)
        times = [stop(world, worker) for _ in range(ROUNDS)]
    after["stop_ns"] = distribution(times)
    save(
        "INT-12a",
        __file__,
        before,
        after,
        [
            {
                "name": "Identical output and recording",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"{ROUNDS} successful commands per path. Compared result and tape bytes.",
            },
            {
                "name": "Interrupt and replay",
                "passed": max(times) < 8_000_000_000,
                "detail": f"Stopped {ROUNDS} guests and replayed all prior replies with no live tools.",
            },
        ],
        "Install the optimized Python wheel and set WASMER_TEST_FILES. On macOS run a complete WASIX command per sample, "
        "first without and then with the optional cancellation token in a shared sandbox. The second series can reuse "
        "compiled artifacts. Compare warm samples as a smoke test only. Then run a separate series with a 30 s guest sleep. "
        "Wait 25 ms after the callback, signal cancellation and time through command return. Sample host memory between "
        "series. Compression and peaks are unmeasured.",
        capability="INT-12",
    )


if __name__ == "__main__":
    main()
