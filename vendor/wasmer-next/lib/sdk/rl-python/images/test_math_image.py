"""Run from the images directory against the installed wasmer-rl wheel."""

import json
from pathlib import Path

import pytest
from wasix_image import python_image
from wheels import assets, verify

GRADER = Path(__file__).with_name("grade_math.py").read_text()


@pytest.fixture(scope="module")
def grade(cache, fixtures):
    with python_image("math", fixtures, cache) as run:
        versions = run("""import sympy, mpmath as m
with m.workdps(60):
    if not abs(m.sqrt(2)**2 - 2) < m.mpf("1e-55"):
        raise ValueError("precision lost")
print(sympy.__version__, m.__version__, sys.platform)
""")
        assert versions.startswith(b"1.14.0 1.3.0 ")
        yield lambda rows: json.loads(run(GRADER, json.dumps(rows).encode()))


def test_exact_and_invalid_rows_share_one_guest(grade):
    cases = [
        ("(x-1)**2", "x*x-2*x+1", "graded", 1),
        ("x/3", "x*(1/3)", "graded", 1),
        ("-x**2", "(-x)**2", "graded", 0),
        ("x-x", "0", "graded", 1),
        ("x**32", "x**16*x**16", "graded", 1),
        ("2", "1+1", "graded", 1),
        ("x", "x**33", "invalid_answer", 0),
        ("1", "x/x", "invalid_answer", 0),
        ("1", "1/0", "invalid_answer", 0),
        ("1", "0**0", "invalid_answer", 0),
        ("x", "x**-1", "invalid_answer", 0),
        ("x", "x//2", "invalid_answer", 0),
        ("1", "x+" * 100 + "1", "invalid_answer", 0),
        ("1", "9" * 257, "invalid_answer", 0),
        ("1", "(2**32)**32", "invalid_answer", 0),
        ("x", "x**(x**2)", "invalid_answer", 0),
        ("1", "print(1)", "invalid_answer", 0),
        ("1", None, "invalid_answer", 0),
        ("(((", "0", "invalid_reference", None),
        ("+x", "x+0", "graded", 1),
    ]
    results = grade([{"reference": a, "answer": b} for a, b, _, _ in cases])
    assert results == [{"status": s, "reward": r} for _, _, s, r in cases]


def test_bad_batch_fails_closed_and_recovers(grade):
    for batch in ([], [{}], [{"reference": "1", "answer": "1"}] * 129, ["x" * 131072]):
        with pytest.raises(RuntimeError, match="ValueError"):
            grade(batch)
    assert grade([{"reference": "x", "answer": "x"}]) == [{"status": "graded", "reward": 1}]


def test_pinned_wheels_reject_corruption(cache):
    for name, record in assets("math").items():
        data = (cache / name).read_bytes()
        with pytest.raises(ValueError, match="digest"):
            verify(name, record, b"!" + data[1:])
        with pytest.raises(ValueError, match="size"):
            verify(name, record, data[:-1])
