import os
from types import SimpleNamespace

import pytest

torch = pytest.importorskip("torch")
pytest.importorskip("peft")

from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker
from incident_grpo import SEED, TEMPERATURE, Learner, trajectory_choices
from incident_rollout import GROUP, branch, rollout
from qwen_policy import Policy


@pytest.mark.parametrize("turn", [-1, 4, 1.0, True, None])
def test_reject_unsupported_prefix(turn):
    with pytest.raises(ValueError, match="branch point"):
        rollout(None, None, scenario("train", 0), SEED, fork=turn)


def test_cannot_replay_empty_prefix():
    with pytest.raises(ValueError, match="branch point"):
        rollout(None, None, scenario("train", 0), SEED, replay=True)


@pytest.mark.parametrize("done", [True, False])
def test_divergence_or_early_end_aborts(done):
    policy = SimpleNamespace(sample=lambda *args: [SimpleNamespace(text="query")])
    replies = iter([{"done": done, "equity_cents": 12}, {"done": False, "equity_cents": 13}])
    worker = SimpleNamespace(save=lambda _: None, restore=lambda _: None, turn=lambda _: next(replies))
    with pytest.raises(RuntimeError, match="terminal" if done else "diverged"):
        branch(worker, policy, ("store", 6, {}), SEED, 1, True)


@pytest.mark.skipif(
    not all(k in os.environ for k in ("QWEN_ROOT", "UNIFIED_INCIDENT_WORKER")),
    reason="requires local model and worker",
)
def test_live_shared_prefix_and_update():
    policy = Policy(SEED, TEMPERATURE)
    case = scenario("train", 3)
    with IncidentWorker() as worker:
        shared = rollout(worker, policy, case, SEED, fork=2)
        stats = worker.stats()
        assert stats["saved"] == 0
        replay = rollout(worker, policy, case, SEED, fork=2, replay=True)
        final = worker.stats()
        assert final["saved"] == 0
    assert shared == replay
    assert final["turns"] - 2 * stats["turns"] == 2 * (GROUP - 1)
    for lane, choices in zip(shared, trajectory_choices(shared), strict=True):
        assert lane.steps[:2] == shared[0].steps[:2]
        assert choices == [c for s in lane.steps[2:] for c in s.command.choices]
        assert lane.steps is not replay[0].steps
    stats = Learner(policy, 1).train(shared)
    assert stats["gradient"] > 0 and not stats["zero_advantage"]
