"""Run the tests in a private WASIX guest, with pytest on the host checking results."""

import json
from pathlib import Path

import pytest
from wasix_image import python_image

ENTRY = Path(__file__).with_name("guest_pytest.py").read_text()


@pytest.fixture(scope="module")
def suite(cache, fixtures):
    with python_image("testing", fixtures, cache) as run:
        yield lambda source: json.loads(run(ENTRY, source.encode()))


def test_ordinary_and_generated_cases_really_run(suite):
    report = suite("""
from hypothesis import given, strategies as st, settings
import pytest

seen = set()

@pytest.mark.parametrize('n', [1, -1, 0])
def test_add(n):
    assert n + 0 == n

@settings(max_examples=32)
@given(st.integers(min_value=-500, max_value=500))
def test_increment(n):
    seen.add(n)
    assert n + 1 > n

def test_generated_count():
    assert len(seen) == 32
""")
    assert report == {
        "exit": 0,
        "collected": 5,
        "passed": 5,
        "failed": 0,
        "errors": 0,
        "skipped": 0,
        "complete": True,
        "details": [],
    }


def test_failing_example_and_fresh_interpreter(suite):
    result = suite("""
from hypothesis import given, strategies as st

@given(st.integers(min_value=0, max_value=20))
def test_counterexample(n):
    assert n < 0

def test_control():
    assert True
""")
    assert result["collected"] == 2 and result["exit"] == 1
    assert result["failed"] == result["passed"] == 1
    assert not result["complete"] and "Falsifying example" in result["details"][0]
    assert suite("def test_recovered(): assert 1 + 1 == 2")["complete"]


def test_collection_errors_skips_and_empty_suites(suite):
    broken = suite("def test_broken(")
    assert broken["errors"] and not broken["complete"] and broken["exit"] != 0
    empty = suite("x = 1")
    assert empty["exit"] == 5 and empty["collected"] == 0 and not empty["complete"]
    skipped = suite("import pytest\ndef test_skip(): pytest.skip('intentionally absent')")
    assert skipped["skipped"] == 1 and skipped["passed"] == 0 and not skipped["complete"]
    with pytest.raises(RuntimeError, match="exceeds"):
        suite(" " * (256 * 1024 + 1))
