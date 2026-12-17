"""Measure queue delay for two lanes and verify an independent live WASIX burst."""

import asyncio
import hashlib
import json
from itertools import islice
from time import perf_counter_ns

from fusion_trials import checked, load
from measure import distribution, save, step_summary
from python_world import footprint
from sandbox_fusion import RunCodeResponse
from starlette.requests import Request
from wasmer_rl.fusion_server import create_app

WIDTH = 8
BURSTS = 1_250


class Echo:
    def run(self, job):
        return RunCodeResponse(status="Success", message=job.code)


async def burst(route, priority, width=WIDTH, guest=False):
    release = asyncio.Event()
    order = []
    wait = [0] * (2 * width)

    async def issue(index):
        async def receive():
            if index == -1:
                await release.wait()
            else:
                wait[index] = perf_counter_ns() - start
                order.append(index)
            return {"type": "http.request", "body": body}

        payload = {"language": "python", "code": str(index)}
        if guest:
            payload.update(code="n = int(input()); print(n*n + 3)", stdin=f"{index}\n", run_timeout=45)
        body = json.dumps(payload).encode()
        scope = {
            "type": "http",
            "state": {"wasmer_realtime": priority and index >= width},
            "headers": [(b"content-type", b"application/json")],
        }
        response = await route(Request(scope, receive))
        if response.status_code != 200:
            raise RuntimeError(response.status_code)
        return response.body

    tasks = [asyncio.create_task(issue(index)) for index in range(-1, 2 * width)]
    await asyncio.sleep(0)
    start = perf_counter_ns()
    release.set()
    replies = await asyncio.gather(*tasks)
    elapsed = perf_counter_ns() - start
    expected = list(range(2 * width))
    if priority:
        expected = []
        urgent = iter(range(width, 2 * width))
        for ordinary in range(width):
            expected.extend(islice(urgent, 3))
            expected.append(ordinary)
        expected.extend(urgent)
    if order != expected or min(wait) <= 0:
        raise ValueError((order, expected))
    for index, body in enumerate(replies, -1):
        result = json.loads(body)
        if guest:
            if checked(RunCodeResponse(**result)) != (0, f"{index * index + 3}\n", ""):
                raise ValueError("incorrect guest result")
        elif result["message"] != str(index):
            raise ValueError("misdirected job")
    return wait, elapsed, b"".join(replies)


async def measure(priority):
    start = footprint()
    began = perf_counter_ns()
    route = create_app(Echo(), max_queue=WIDTH * 2).routes[0].endpoint
    setup = perf_counter_ns() - began
    first, _, _ = await burst(route, priority)
    ordinary, realtime = [], []
    elapsed = 0
    digest = hashlib.sha256()
    for _ in range(BURSTS):
        delays, duration, replies = await burst(route, priority)
        elapsed += duration
        ordinary.extend(delays[:WIDTH])
        realtime.extend(delays[WIDTH:])
        digest.update(replies)
    live = footprint()
    row = {
        "start": start,
        "live": live,
        "cold": first[0],
        "warm": ordinary + realtime,
        "elapsed_ns": elapsed,
        "setup_ns": setup,
    }
    return dict(
        step_summary([row]),
        batch_ns=distribution(ordinary),
        realtime_ns=distribution(realtime),
        sha256=digest.hexdigest(),
    )


async def main():
    before = await measure(False)
    after = await measure(True)
    _, runner = load()
    route = create_app(runner, max_queue=4).routes[0].endpoint
    await burst(route, True, width=2, guest=True)
    save(
        "RT-05",
        __file__,
        before,
        after,
        [
            {
                "name": "FIFO within lanes and bounded batch progress",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified the grant order and every reply across {BURSTS} measured bursts with {WIDTH} requests per lane plus a held worker per burst in each mode.",
            },
            {
                "name": "Independent guest jobs",
                "passed": True,
                "detail": "Five real WASIX jobs returned the expected numeric result on the correct request after reordering.",
            },
        ],
        "One event loop and one synchronous echo worker, FIFO then trusted priority. Each burst has an occupied worker, then eight normal and eight time-sensitive requests. Queue delay starts at release of the held upload and stops as each waiting request starts its upload. Exclude one warmup burst. Rate counts queued replies through final response including the leading job's work. This measures the application route with a small fixed reply, excluding sockets and guest execution. Memory is process-wide with possible allocator reuse and compression. The separate live WASIX check is untimed.",
    )


if __name__ == "__main__":
    asyncio.run(main())
