"""Measure the veRL native tool with a fresh independent branch per episode."""

import asyncio
import hashlib
import json
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint
from wasmer_rl import World
from wasmer_rl.verl import WasmerTool

SOURCE = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
STEPS = 257
RUNS = 7


async def series(tool):
    if tool is None:
        template = World.create(SOURCE.read_bytes())
    rows = []
    digest = hashlib.sha256()
    for seed in range(RUNS):
        start = footprint()
        t = perf_counter_ns()
        if tool:
            instance, resp = await tool.create(create_kwargs={"seed": seed})
            value = json.loads(resp.text)["observation"]
        else:
            env = template.fork()
            value = env.reset(seed=seed)[0]
        setup = perf_counter_ns() - t
        if value != seed:
            raise ValueError("wrong seed")
        times = []
        total = 0
        for i in range(STEPS):
            action = (i + seed) % 2
            total += action
            t = perf_counter_ns()
            if tool:
                response, score, metrics = await tool.execute(instance, {"actions": [action]})
                result = json.loads(response.text)
                obs = result["observation"]
                done = result["terminated"] or result["truncated"]
                step = metrics["steps"]
            else:
                obs, score, terminal, truncated, info = env.step(action)
                done = terminal or truncated
                step = info["step"]
            times.append(perf_counter_ns() - t)
            if (obs, score, step, done) != (seed + total, action, i + 1, False):
                raise ValueError("incorrect transition")
            digest.update(json.dumps([seed, obs, score, step, done]).encode())
        rows.append(
            {
                "start": start,
                "live": footprint(),
                "setup_ns": setup,
                "cold": times[0],
                "warm": times[1:],
                "elapsed_ns": sum(times[1:]),
            }
        )
        if tool:
            if await tool.calc_reward(instance) != total:
                raise ValueError("incorrect score")
            await tool.release(instance)
    return dict(step_summary(rows), sha256=digest.hexdigest())


async def main():
    tool = WasmerTool({"module_path": SOURCE, "actions": 2, "max_steps": STEPS + 1, "max_instances": 1})
    direct = await series(None)
    wrapped = await series(tool)
    save(
        "INT-03",
        __file__,
        direct,
        wrapped,
        [
            {
                "name": "veRL and direct World steps agree",
                "passed": direct["sha256"] == wrapped["sha256"],
                "detail": f"Verified {RUNS * STEPS} ordered replies per path and {RUNS} complete tool returns.",
            }
        ],
        "Use Python 3.12 with the optimized SDK and verl extra on macOS. Compare direct steps to "
        "one action per BaseTool.execute call on the same episode fixture. Include async dispatch, "
        "commit and JSON parsing. Exclude compilation, release, model inference and reward replay. "
        "Measure host memory with the session live. Peak and compression were not measured.",
    )


if __name__ == "__main__":
    asyncio.run(main())
