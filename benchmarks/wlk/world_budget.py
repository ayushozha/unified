"""Compare metered steps with and without a cumulative host budget."""

from pathlib import Path
from struct import pack

from wasmer_rl import AgentBudget, World

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 1025


def setup(limited):
    world = World.create(FIXTURE.read_bytes())
    world.reset(seed=5)
    budget = AgentBudget(fuel=1_000_000, calls=COUNT)
    if limited:
        world.attach_budget(budget)

    def step(i):
        obs, reward, term, trunc, info = world.step(1)
        if limited and i == COUNT - 1:
            fuel, calls = budget.remaining
            if calls != 0 or not 0 < fuel < 1_000_000:
                raise ValueError("unexpected balance")
            try:
                world.step(1)
            except RuntimeError as error:
                if "call limit" not in str(error):
                    raise
            else:
                raise ValueError("extra call admitted")
        return pack("<id??Q", obs, reward, term, trunc, info["step"])

    return step


if __name__ == "__main__":
    compare("AGT-19", __file__, setup, COUNT,
            b"".join(pack("<id??Q", 5 + i, 1, False, False, i) for i in range(1, COUNT + 1)),
            "Compare standard per-call instruction metering with the additional cumulative account. "
            "Each limited trial verifies the final balance and rejection of one extra call.")
