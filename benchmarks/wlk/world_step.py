"""Exercise scalar transitions against the raw numeric guest export."""

from pathlib import Path
from struct import pack

from wasmer_rl import World

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 2049


def setup(structured):
    world = World.create(FIXTURE.read_bytes())
    obs, _ = world.reset(seed=0)
    if obs != 0:
        raise ValueError("invalid initial state")

    def step(i):
        if structured:
            obs, reward, terminated, truncated, info = world.step(1)
            if info["step"] != i + 1:
                raise ValueError("episode position mismatch")
        else:
            obs, reward, terminated, truncated = world.call("step", 1)
        return pack("<id??", obs, reward, terminated, truncated)

    return step


if __name__ == "__main__":
    compare("SDK-06", __file__, setup, COUNT,
            b"".join(pack("<id??", i + 1, 1.0, False, False) for i in range(COUNT)),
            "Call the same guest export through raw numeric arguments and structured steps. "
            "Each structured transition validates finite rewards, flags and the episode position.")
