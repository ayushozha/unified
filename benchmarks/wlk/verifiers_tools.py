"""Measure local Prime Verifiers dispatch over the same Wasmer step tool."""

import asyncio
import hashlib
import json
from time import perf_counter_ns

from datasets import Dataset
from measure import ROOT, save, step_summary
from python_world import footprint
from verifiers import legacy as vf
from verifiers.legacy.types import ToolCall
from wasmer_rl import World
from wasmer_rl.verifiers import WasmerStatefulToolEnv

EPISODE = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
STEPS = 257
RUNS = 7


def advance(action: int, *, world) -> int:
    """Return the updated counter."""
    return world.step(action)[0]


async def series(world, env, messages):
    digest = hashlib.sha256()
    samples = []
    for trial in range(RUNS):
        start = footprint()
        before = perf_counter_ns()
        if env:
            state = await env.setup_state(vf.State())
        else:
            branch = world.fork()
        setup = perf_counter_ns() - before
        times = []
        total = 0
        for i in range(STEPS):
            action = (trial + i) % 2
            total += action
            t = perf_counter_ns()
            if env:
                response = (await env.env_response(messages[action], state))[0].content
            else:
                response = str(advance(action, world=branch))
            times.append(perf_counter_ns() - t)
            if response != str(total):
                raise ValueError("incorrect counter")
            digest.update(json.dumps([trial, i, response]).encode())
        samples.append(
            {
                "start": start,
                "live": footprint(),
                "setup_ns": setup,
                "cold": times[0],
                "warm": times[1:],
                "elapsed_ns": sum(times[1:]),
            }
        )
        if env:
            await env.release_world(state)
    return dict(step_summary(samples), sha256=digest.hexdigest())


async def main():
    world = World.create(EPISODE.read_bytes())
    world.reset(seed=0)
    data = Dataset.from_list([{"question": "Advance the counter.", "answer": "1"}])
    env = WasmerStatefulToolEnv(world, [advance], dataset=data)
    messages = [
        [
            vf.AssistantMessage(
                tool_calls=[ToolCall(name="advance", id=str(i), arguments=json.dumps({"action": i}))]
            )
        ]
        for i in range(2)
    ]
    direct = await series(world, None, messages)
    wrapped = await series(world, env, messages)
    save(
        "INT-06a",
        __file__,
        direct,
        wrapped,
        [
            {
                "name": "State and ordered tool responses",
                "passed": direct["sha256"] == wrapped["sha256"] and world.step(0)[0] == 0,
                "detail": f"Verified {RUNS * STEPS} replies per path across {RUNS} branches and checked the template.",
            }
        ],
        "Install the optimized SDK with the verifiers extra on macOS. Run the trusted tool directly, then "
        "through the official StatefulToolEnv message parser and dispatcher. Exclude dataset preparation, "
        "message construction, scoring, cleanup and model inference. Memory includes imports and the "
        "shared template. Peak allocation and compression are unmeasured.",
        capability="INT-06",
    )


if __name__ == "__main__":
    asyncio.run(main())
