"""Compare sequential and parallel execution of the same 16 active lanes."""

import os
from pathlib import Path
from struct import pack

from wasmer_rl import Pool, World

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
ACTIONS = list(range(4, 20))
COUNT = 513
WORKERS = min(4, len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count() or 1)


def setup(parallel):
    world = World.create(FIXTURE.read_bytes())
    if parallel:
        pool = Pool(world, len(ACTIONS), workers=WORKERS)

        def run():
            return pool.step_batch(ACTIONS)
    else:
        worlds = [world.fork() for _ in ACTIONS]

        def run():
            return [w.step(a) for w, a in zip(worlds, ACTIONS, strict=True)]

    def step(_):
        return b"".join(pack("<id??Q", obs, reward, term, trunc, info["step"])
                        for obs, reward, term, trunc, info in run())

    return step


if __name__ == "__main__":
    compare("SDK-07", __file__, setup, COUNT,
            b"".join(pack("<id??Q", a * n, a, False, False, n)
                     for n in range(1, COUNT + 1) for a in ACTIONS),
            f"Compare {len(ACTIONS)} sequential world.step calls with a {WORKERS}-worker step_batch. "
            "The unit of throughput is complete batches per second. Verify every field in lane order.")
