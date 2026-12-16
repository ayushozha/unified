"""Compare busy request admission on the same loop, then check a real loopback guest."""

import asyncio
import hashlib
import importlib.util
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from time import perf_counter_ns

import psutil
from fusion_trials import COUNT, checked, load, trial
from measure import ROOT, save, step_summary
from python_world import footprint
from sandbox_fusion import RunCodeResponse, run_code
from starlette.requests import Request
from wasmer_rl import fusion_server

SDK = Path("vendor/wasmer-next/lib/sdk/rl-python")
sys.path.insert(0, str(ROOT / SDK / "tests"))
from fusion_listener import listener

REFERENCE = "2c5e7833c5ddf26bb125607f9dc6ff1f92d67c3a"
N = 10_000
JOB = b'{"code":"pass","language":"python"}'
PAYLOAD = JOB.ljust(1 << 20)


def baseline():
    source = subprocess.check_output(
        ["git", "show", f"{REFERENCE}:{SDK}/python/wasmer_rl/fusion_server.py"], cwd=ROOT
    )
    with TemporaryDirectory() as directory:
        path = Path(directory) / "old.py"
        path.write_bytes(source)
        spec = importlib.util.spec_from_file_location("wasmer_rl._old_fusion", path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module


class Occupied:
    def __init__(self):
        self.entered = Event()
        self.release = Event()
        self.calls = 0

    def run(self, req):
        self.calls += 1
        self.entered.set()
        if not self.release.wait(90):
            raise TimeoutError("load test exceeded time limit")
        return RunCodeResponse(status="Failed", message="test")


async def measure(server):
    occupied = Occupied()
    route = server.create_app(occupied).routes[0].endpoint
    received = 0
    digest = hashlib.sha256()

    def request(data):
        async def receive():
            nonlocal received
            if data is PAYLOAD:
                received += len(data)
            return {"type": "http.request", "body": data}

        return Request({"type": "http", "headers": [(b"content-type", b"application/json")]}, receive)

    setup = perf_counter_ns()
    first = asyncio.create_task(route(request(JOB)))
    try:
        if not await asyncio.to_thread(occupied.entered.wait, 10):
            raise TimeoutError("expected one occupied worker")
        start = footprint()
        times = []
        for i in range(N + 1):
            item = request(PAYLOAD)
            begin = perf_counter_ns()
            if i == 1:
                warm = begin
            response = await route(item)
            times.append(perf_counter_ns() - begin)
            if response.status_code != 503:
                raise ValueError(response.status_code)
            digest.update(response.body)
        elapsed = perf_counter_ns() - warm
        live = footprint()
    finally:
        occupied.release.set()
        if (await first).status_code != 200:
            raise ValueError("held worker did not finish")
    if occupied.calls != 1:
        raise ValueError("unexpected admission")
    return dict(
        step_summary(
            [
                {
                    "start": start,
                    "live": live,
                    "cold": times[0],
                    "warm": times[1:],
                    "elapsed_ns": elapsed,
                    "setup_ns": warm - setup - times[0],
                }
            ]
        ),
        read_bytes=received,
        sha256=digest.hexdigest(),
    )


async def comparison():
    return await measure(baseline()), await measure(fusion_server)


if __name__ == "__main__":
    before, after = asyncio.run(comparison())
    _, runner = load()
    app = fusion_server.create_app(runner, max_queue=1, max_rss_bytes=psutil.virtual_memory().total)
    with listener(app) as url:
        guest = trial(lambda req: checked(run_code(req, endpoint=url, max_attempts=1, client_timeout=150)))
    save(
        "PAR-09a",
        __file__,
        before,
        after,
        [
            {
                "name": "Same busy status and payload",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"One occupied worker, {N + 1} declined requests on each route.",
            },
            {
                "name": "Early decline",
                "passed": before["read_bytes"] == (N + 1) * len(PAYLOAD) and after["read_bytes"] == 0,
                "detail": f"Delivered {before['read_bytes']} bytes to the original application and {after['read_bytes']} to the new one.",
            },
            {
                "name": "Loopback jobs",
                "passed": guest["warm_step_ns"]["n"] == COUNT - 1,
                "detail": f"All {COUNT} WASIX results matched the independent arithmetic check with the RSS guard on. Digest {guest['sha256']}.",
            },
        ],
        f"Use the installed release SDK with current Python modules and fusion and metrics extras, WASMER_TEST_FILES and the local Git reference {REFERENCE}. Compare the old and new routes sequentially with a held worker and prebuilt 1 MiB bodies. Times measure application rejection only, excluding network, transport buffers, guest execution and request construction. Throughput includes validation. Measure footprint and RSS in one shared process with possible system compression. Then run an independent loopback WASIX smoke check.",
        capability="PAR-09",
    )
