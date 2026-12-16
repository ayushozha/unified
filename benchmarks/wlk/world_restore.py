"""Verify repeated recovery from an immutable handle and a compressed file."""

from pathlib import Path
from struct import pack
from tempfile import TemporaryDirectory

from wasmer_rl import World

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 1025


def setup(disk):
    world = World.create(FIXTURE.read_bytes())
    world.reset(seed=5)
    world.step(4)
    if disk:
        directory = TemporaryDirectory()
        path = Path(directory.name) / "step.wchk"
        world.save(path)

        def restore():
            world.restore(Path(directory.name) / "step.wchk")
    else:
        handle = world.snapshot()

        def restore():
            world.rewind(handle)

    def step(i):
        restore()
        obs, reward, term, trunc, info = world.step(i + 4)
        memory = memoryview(world.snapshot())
        return pack("<id??Q", obs, reward, term, trunc, info["step"]) + memory[:4].tobytes()

    return step


if __name__ == "__main__":
    compare("SDK-12", __file__, setup, COUNT,
            b"".join(pack("<id??Qi", 13 + i, i + 4, False, False, 2, 13 + i) for i in range(COUNT)),
            "Compare an in-memory rewind with restoring a compressed local file. "
            "Each operation then steps the guest and verifies its global, episode counter and memory. "
            "The file is written once per process at setup. Repeated reads may use the OS cache.")
