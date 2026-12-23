"""Step eight visual environments: Gymnasium's vector runners against a Wasmer pool.

Every environment paints the same 84x84x4 screen. Prints one JSON line per runner.
Needs numpy, gymnasium and a built wasmer_rl on the path.
"""

import hashlib
import json
import sys
import time
from pathlib import Path

import gymnasium as gym
import numpy as np
from gymnasium.vector import AsyncVectorEnv, AutoresetMode, SyncVectorEnv

LANES = 8
SHAPE = (84, 84, 4)
WORDS = np.arange(84 * 84, dtype=np.uint32)
FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/frames.wat"


class Screen(gym.Env):
    observation_space = gym.spaces.Box(0, 255, SHAPE, np.uint8)
    action_space = gym.spaces.Discrete(1 << 20)

    def _paint(self, first):
        return (WORDS + np.uint32(first)).view(np.uint8).reshape(SHAPE)

    def reset(self, *, seed=None, options=None):
        self._step = 0
        return self._paint(0), {}

    def step(self, action):
        self._step += 1
        return self._paint(self._step + int(action)), 1.0, False, False, {}


def native(kind):
    options = {"autoreset_mode": AutoresetMode.DISABLED}
    if kind is AsyncVectorEnv:
        options["shared_memory"] = True
    env = kind([Screen] * LANES, **options)
    env.reset(seed=0)
    return (lambda actions: env.step(actions)[0]), env.close


def world():
    from wasmer_rl import Pool, World, frames

    template = World.builder(FIXTURE.read_bytes()).fuel(100_000_000).create()
    pool = Pool(template, LANES, workers=4)
    pool.reset_batch([0] * LANES)
    out = np.empty((LANES, *SHAPE), np.uint8)

    def step(actions):
        rows = pool.step_batch(actions.tolist())
        return frames.stack(frames.read_pool(pool, [r[0] for r in rows]), out)

    return step, lambda: None


def main(name, count):
    runners = {"sync": lambda: native(SyncVectorEnv), "async": lambda: native(AsyncVectorEnv), "world": world}
    step, close = runners[name]()
    digest, times = hashlib.sha256(), []
    for i in range(count + 1):
        actions = np.arange(LANES) + i
        start = time.perf_counter_ns()
        batch = step(actions)
        times.append(time.perf_counter_ns() - start)
        digest.update(batch)
    close()
    print(json.dumps({"step": times, "sha256": digest.hexdigest()}))


if __name__ == "__main__":
    main(sys.argv[1], int(sys.argv[2]))
