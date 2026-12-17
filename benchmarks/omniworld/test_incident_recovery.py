"""A repeatable failure injection followed by real unforced CPU generation."""

import os

import pytest

pytest.importorskip("torch")
pytest.importorskip("peft")

from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker
from incident_grpo import SEED, TEMPERATURE, Learner
from incident_rollout import GROUP, Attempt, Lane, needs_retry, recover
from qwen_policy import Policy


@pytest.mark.parametrize(
    "rewards,expected",
    [
        ([0.0] * GROUP, True),
        ([1.4] * GROUP, True),
        ([2.0] * GROUP, False),
        ([0.0, 1.0] * (GROUP // 2), False),
    ],
)
def test_constant_failure_only(rewards, expected):
    lanes = [Lane(grade={"reward": v}) for v in rewards]
    assert needs_retry(lanes) is expected


@pytest.mark.parametrize("rewards", [[], [None] * GROUP, [float("nan")] * GROUP, [2.1] * GROUP])
def test_reject_missing_or_unverified_results(rewards):
    with pytest.raises(ValueError):
        needs_retry([Lane(grade=None if v is None else {"reward": v}) for v in rewards])


def test_no_selection_by_reward():
    original = [Lane(grade={"reward": 1.2})] * GROUP
    worse = [Lane(grade={"reward": 0.3})] * GROUP
    assert Attempt(original).selected is original
    assert Attempt(original, worse).selected is worse


def test_worker_version_and_depth():
    class OldWorker:
        slots = GROUP + 1

    for fork in (0, 4, True):
        with pytest.raises(ValueError, match="depth"):
            recover(OldWorker(), None, scenario("train", 3), SEED, fork=fork)
    with pytest.raises(ValueError, match="slots"):
        recover(OldWorker(), None, scenario("train", 3), SEED, fork=1)


@pytest.mark.skipif(
    not all(k in os.environ for k in ("QWEN_ROOT", "UNIFIED_INCIDENT_WORKER")),
    reason="requires verified local runtimes",
)
def test_retry_rewinds_two_steps_and_preserves_all_counts():
    import sys
    from pathlib import Path

    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "wlk"))
    from retry_groups import ForcedFailure

    policy = Policy(SEED, TEMPERATURE)
    with IncidentWorker() as worker:
        result = recover(worker, ForcedFailure(policy), scenario("train", 3), SEED, fork=3)
        stats = worker.stats()
        assert stats["saved"] == 0
        assert all(l.grade["reward"] == 0 for l in result.original)
        assert result.retry and not needs_retry(result.retry)
        assert all(l.prefix == 1 for l in result.retry)
        assert stats["turns"] == 3 + sum(
            len(l.steps) - l.prefix for lanes in (result.original, result.retry) for l in lanes
        )
        for lane in result.retry:
            assert lane.steps[0] is result.original[0].steps[0]
            assert lane.steps[-1].reply["done"]
        normal = recover(worker, policy, scenario("train", 3), SEED, fork=2)
        assert normal.retry is None and worker.stats()["saved"] == 0
    learned = Learner(policy, 1).train(result.selected)
    assert not learned["zero_advantage"] and learned["gradient"] > 0
