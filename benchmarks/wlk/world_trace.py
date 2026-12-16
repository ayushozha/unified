"""Compare plain stepping with optional inspection on a private trajectory."""

from pathlib import Path
from struct import pack

from wasmer_rl import World, trace

from python_trials import compare

FIXTURE = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 1025


def setup(inspect):
    template = World.create(FIXTURE.read_bytes())
    template.reset(seed=5)
    if inspect:
        frames = trace(template, (1 for _ in range(COUNT)))

        def transition(i):
            frame = next(frames)
            delta = frame["diff"]
            if (frame["error"] or delta["episode_after"] != (i+1, False)
                    or delta["memory"]["dirty_4k_chunks"] != 1 or not delta["changed_globals"]):
                raise ValueError("invalid trace")
            return frame["result"]
    else:
        branch = template.fork()

        def transition(_):
            return branch.step(1)

    def step(i):
        obs, reward, term, trunc, info = transition(i)
        return pack("<id??Q", obs, reward, term, trunc, info["step"])

    return step


if __name__ == "__main__":
    compare("SDK-18", __file__, setup, COUNT,
            b"".join(pack("<id??Q", 5 + i, 1, False, False, i) for i in range(1, COUNT + 1)),
            "Compare plain stepping on a fork to lazy diagnostics with one memory page. "
            "Every traced step checks the preceding state, changed chunk, private globals and episode.")
