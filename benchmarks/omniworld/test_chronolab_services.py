"""Verify the input contracts without executing any application code on the host."""

from dataclasses import replace

import pytest
from chronolab_contract import SERVICE_PATHS
from chronolab_scenarios import SIZES, scenario
from chronolab_services import MAX_SOURCE_BYTES, Services, validate_source
from chronolab_sources import sources


@pytest.mark.parametrize("split", SIZES)
def test_only_active_source_files_enter_the_guest(split):
    changes = set()
    for i in range(SIZES[split]):
        case = scenario(split, i)
        files = sources(case)
        valid = sources(replace(case, service=None))
        assert files.keys() == SERVICE_PATHS.keys()
        for path, source in files.items():
            validate_source(path, source)
        modified = {path for path in files if files[path] != valid[path]}
        assert modified == ({f"/app/{case.service}.py"} if case.service else set())
        if case.service:
            changes.add((case.variant, case.service))
    assert len(changes) == (3 if split == "train" else 6)


def test_guest_only():
    case = scenario("train", 2)
    with pytest.raises(RuntimeError, match="WASIX guest"):
        Services(case.settings(), sources(case))


@pytest.mark.parametrize("path", ["", "checkout.py", "/app/other.py", "/app/pricing.py ", None])
def test_exact_paths(path):
    with pytest.raises(ValueError, match="unknown service"):
        validate_source(path, "")


@pytest.mark.parametrize(
    "body",
    [
        "",
        "unit_cents +",
        "unit_cents // 0",
        "unknown_name",
        "unit_cents ** 3",
        "unit_cents * 3.2",
        "unit_cents - units",
        "unit_cents * unit_cents",
        "unit_cents if units else 0",
        "0" * (MAX_SOURCE_BYTES + 1),
        "unit_cents + " * 20 + "units",
        "True",
        "unit_cents < units",
        "units\n    return units",
    ],
)
def test_reject_invalid_formulas_before_publication(body):
    with pytest.raises((ValueError, TypeError)):
        validate_source("/app/checkout.py", f"def invoice(unit_cents, units):\n    return {body}\n")


@pytest.mark.parametrize(
    "source",
    [
        "def wrong(score, threshold): return score < threshold",
        "def allow(score): return score < 1",
        "def allow(score, threshold=1): return score < threshold",
        "def allow(score, threshold): return 1",
        "def allow(score, threshold): return score < threshold < 1",
    ],
)
def test_risk_requires_a_simple_decision(source):
    with pytest.raises(ValueError):
        validate_source("/app/risk.py", source)
