"""Measure manual replay and the installed streaming verifier on 1,000 episodes."""

import json
from pathlib import Path
from struct import pack
from tempfile import TemporaryDirectory

from wasmer_rl import Program

from python_trials import compare

GUEST = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
COUNT = 100
PER_FILE = 10


def record(seed):
    return dict(seed=seed, initial=seed, steps=[
        dict(action=1, observation=seed+1, reward=1.0, terminated=False, truncated=False),
        dict(action=3, observation=seed+4, reward=3.0, terminated=False, truncated=True),
    ])


def setup(native):
    program = Program(GUEST.read_bytes())
    folder = TemporaryDirectory()
    for i in range(COUNT):
        start = 100 + i * PER_FILE
        rows = (json.dumps(record(s)) for s in range(start, start + PER_FILE))
        (Path(folder.name) / str(i)).write_text("\n".join(rows))

    def step(index):
        path = Path(folder.name) / str(index)
        if native:
            report = json.loads(program.verify_parity(path, expected_runs=PER_FILE))
            return pack("<III", report["runs"], report["matched"], report["failed"])
        count = 0
        for row in path.read_text().splitlines():
            r = json.loads(row)
            w = program.create()
            if w.reset(seed=r["seed"])[0] != r["initial"]:
                raise ValueError("reset")
            for s in r["steps"]:
                if w.step(s["action"])[:4] != (s["observation"], s["reward"], s["terminated"], s["truncated"]):
                    raise ValueError("step")
            count += 1
        return pack("<III", count, count, 0)

    return step


if __name__ == "__main__":
    compare("INF-17", __file__, setup, COUNT, pack("<III", PER_FILE, PER_FILE, 0)*COUNT,
            "Compare manual Python replay with Program.verify_parity on 1,000 generated reference "
            "episodes per process. Each operation reads and checks ten two-step episodes from a local file.")
