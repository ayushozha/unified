"""Compare the built-in synchronous runner to an ordered native pool."""

from pathlib import Path
from struct import pack

from gymnasium.vector import AutoresetMode, SyncVectorEnv
import numpy as np
from wasmer_rl import World
from wasmer_rl.gymnasium import WorldEnv, WorldVectorEnv

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
ACTIONS = np.arange(4, 12)
COUNT = 513


def setup(parallel):
    template = World.create(FIXTURE.read_bytes())
    if parallel:
        env = WorldVectorEnv(template, 12, len(ACTIONS))
    else:
        env = SyncVectorEnv([lambda: WorldEnv(template, 12)] * len(ACTIONS),
                            autoreset_mode=AutoresetMode.DISABLED)
    obs, _ = env.reset(seed=1)
    if obs.tolist() != list(range(1, len(ACTIONS) + 1)):
        raise ValueError("seed order mismatch")

    def step(_):
        obs, rewards, term, trunc, info = env.step(ACTIONS)
        if not info["_step"].all():
            raise ValueError("missing episode positions")
        return b"".join(pack("<id??Q", *row) for row in
                        zip(obs, rewards, term, trunc, info["step"], strict=True))

    return step


if __name__ == "__main__":
    compare("INT-07", __file__, setup, COUNT,
            b"".join(pack("<id??Q", index + int(a) * n, int(a), False, False, n)
                     for n in range(1, COUNT + 1) for index, a in enumerate(ACTIONS, 1)),
            "Compare Gymnasium SyncVectorEnv(WorldEnv) with WorldVectorEnv on eight seeded lanes. "
            "A step is one complete vector. Check observations, rewards, both stop flags and step info.")
