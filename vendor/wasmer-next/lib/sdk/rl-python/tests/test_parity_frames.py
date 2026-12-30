"""Use Python's standard packed layout as an independent WPR1 producer."""

import json
from pathlib import Path
from struct import pack

import pytest
import wasmer_rl


@pytest.fixture(scope="module")
def program():
    guest = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"
    return wasmer_rl.Program(guest.read_bytes())


def episode(seed, flags=2):
    return (
        pack("<4sIQi", b"WPR1", 2, seed, seed)
        + pack("<iidB", 1, seed + 1, 1.0, 0)
        + pack("<iidB", 3, seed + 4, 3.0, flags)
    )


def test_independent_frame_encoder(program):
    data = b"".join(episode(i, 0 if i in (300, 500) else 2) for i in range(100, 1100))
    before = memoryview(data)
    report = json.loads(program.verify_parity_frames(data, expected_runs=1000))
    assert report == {
        "runs": 1000,
        "matched": 998,
        "failed": 2,
        "first_mismatch": {"run": 201, "step": 2, "field": "truncated"},
    }
    assert before.tobytes() == data
    with pytest.raises(ValueError):
        program.verify_parity_frames(data, expected_runs=999)


def test_negative_values_and_independent_reset(program):
    data = pack("<4sIQi", b"WPR1", 1, 1, 1) + pack("<iidB", -5, -4, -5.0, 0)
    assert json.loads(program.verify_parity_frames(data + episode(9)))["matched"] == 2


@pytest.mark.parametrize("data", [b"", episode(9)[:-1], episode(3, 4), episode(9) + b"x"])
def test_reject_bad_frame(program, data):
    with pytest.raises(ValueError):
        program.verify_parity_frames(data)


def test_mutable_views_are_never_borrowed_across_detach(program):
    with pytest.raises(TypeError):
        program.verify_parity_frames(bytearray(episode(1)))
