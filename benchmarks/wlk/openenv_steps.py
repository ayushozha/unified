"""Check the official OpenEnv wire protocol against direct seeded steps."""

import asyncio
import hashlib
import json
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint
from wasmer_rl import World
from wasmer_rl.gymnasium import WorldEnv
from wasmer_rl.openenv import WasmerOpenEnvClient, WasmerOpenEnvProvider

EPISODE = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
TURNS = 257
RUNS = 7


async def series(template, remote):
    digest = hashlib.sha256()
    runs = []
    for seed in range(RUNS):
        start = footprint()
        t = perf_counter_ns()
        provider = None
        try:
            if remote:
                provider = WasmerOpenEnvProvider(template, actions=2)
                env = await WasmerOpenEnvClient.from_env("wasmer/world", use_docker=False, provider=provider)
                initial = (await env.reset(seed=seed)).observation.value
            else:
                env = WorldEnv(template, 2)
                initial = env.reset(seed=seed)[0]
            setup = perf_counter_ns() - t
            if initial != seed:
                raise ValueError("reset drift")
            times = []
            expected = seed
            for turn in range(TURNS):
                action = (turn + seed) % 2
                expected += action
                t = perf_counter_ns()
                if remote:
                    response = await env.step(action)
                    obs, reward, done = response.observation.value, response.reward, response.done
                else:
                    obs, reward, terminal, truncated, _ = env.step(action)
                    done = terminal or truncated
                times.append(perf_counter_ns() - t)
                if (obs, reward, done) != (expected, float(action), False):
                    raise ValueError("invalid transition")
                digest.update(json.dumps([seed, turn, obs, reward, done]).encode())
            if remote and (await env.state()).step_count != TURNS:
                raise ValueError("state drift")
            runs.append(
                {
                    "start": start,
                    "live": footprint(),
                    "setup_ns": setup,
                    "cold": times[0],
                    "warm": times[1:],
                    "elapsed_ns": sum(times[1:]),
                }
            )
            if remote:
                await env.close()
            else:
                env.close()
        finally:
            if provider is not None:
                provider.stop()
    return dict(step_summary(runs), sha256=digest.hexdigest())


async def main():
    template = World.create(EPISODE.read_bytes())
    direct = await series(template, False)
    provider = await series(template, True)
    save(
        "INT-05",
        __file__,
        direct,
        provider,
        [
            {
                "name": "Per-session step and state parity",
                "passed": direct["sha256"] == provider["sha256"],
                "detail": f"Checked {TURNS * RUNS} ordered observations, rewards and stop flags per path and {RUNS} server step counts.",
            }
        ],
        "Install the optimized Wasmer SDK and the openenv extra on macOS. Run seven direct WorldEnv episodes "
        "and then seven separate EnvClient.from_env sessions over loopback using openenv-core 0.3.0. Setup "
        "includes reset and connection where applicable. Include both ends of each WebSocket turn in elapsed "
        "time. Validation, shutdown and guest compilation are separate. Both paths share imports. Memory covers "
        "the host and server thread together. Peak and compression were not sampled.",
    )


if __name__ == "__main__":
    asyncio.run(main())
