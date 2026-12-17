import math
import os

import pytest

torch = pytest.importorskip("torch")
pytest.importorskip("peft")

from chronolab_contract import SERVICE_PATHS
from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker
from incident_grpo import CLIP, SEED, TEMPERATURE, Learner, advantages, objective
from incident_rollout import GROUP, LEDGER, REPAIR, Step, request, rollout
from qwen_policy import Command, Policy, patches


def test_equal_returns_have_no_credit():
    assert not advantages([1.4] * GROUP).any()
    mixed = advantages([1.4, 2] * (GROUP // 2))
    assert abs(mixed.sum()) < 1e-5
    assert 0.99 < mixed.std() < 1.0


@pytest.mark.parametrize(
    "rewards", [[1] * 7, [1] * 9, [math.inf] * GROUP, [math.nan] * GROUP, [-0.1] * GROUP, [2.1] * GROUP]
)
def test_bad_grades(rewards):
    with pytest.raises(ValueError):
        advantages(rewards)


def test_clipping_sign_and_padded_kl():
    x = torch.tensor([[0.75, 0.25, 0.0], [0.25, 0.75, 0.0]]).log().requires_grad_()
    old = torch.tensor([0.5, 0.5]).log()
    action = torch.tensor([0, 0])
    loss, kl, _, clipped = objective(x, x.detach(), action, old, torch.tensor([1.0, -1.0]))
    torch.testing.assert_close(loss, torch.tensor([-1 - CLIP, 1 - CLIP]))
    assert clipped.all() and not kl.any()
    loss.sum().backward()
    assert torch.isfinite(x.grad).all()
    ref = torch.tensor([[0.5, 0.5, 0.0]] * 2).log()
    _, kl, _, clipped = objective(x, ref, action, old, torch.tensor([-1.0, 1.0]))
    assert not clipped.any()
    torch.testing.assert_close(kl, torch.tensor([0.75 * math.log(1.5) + 0.25 * math.log(0.5)] * 2))
    with pytest.raises(ValueError, match="legal"):
        objective(x, ref, action + 2, old, old)
    with pytest.raises(ValueError, match="legal"):
        objective(x, torch.zeros_like(x), action, old, old)


def test_visible_context_changes_after_success_only():
    files = {k: "def f(): return old" for k in SERVICE_PATHS}
    sql = request("wholesale", 6, files, [])
    assert "quantity" in sql[0]
    steps = [
        Step(
            Command(sql[1][0], (), ()),
            {"ok": True, "result": {"rows": [[17]]}, "equity_cents": 12, "done": False},
        )
    ]
    text, options = request("wholesale", 6, files, steps)
    assert "17" in text and options == LEDGER
    rejected = Step(steps[0].command, {**steps[0].reply, "ok": False, "result": None, "error": "bad query"})
    assert "bad query" in request("wholesale", 6, files, [rejected])[0]
    for op in LEDGER[:2]:
        steps.append(
            Step(Command(op, (), ()), {"ok": True, "done": False, "result": None, "equity_cents": 32})
        )
    text, options = request("wholesale", 6, files, steps)
    assert "settle()" in text and options == REPAIR
    edit = patches()[0]
    path = next(iter(files))
    reply = {"ok": False, "done": False, "result": path, "equity_cents": 32}
    steps.append(Step(Command(edit, (), ()), reply))
    assert "unit_cents * units" not in request("wholesale", 6, files, steps)[0]
    reply["ok"] = True
    assert "unit_cents * units" in request("wholesale", 6, files, steps)[0]
    assert all("old" in s for s in files.values())
    reply["done"] = True
    with pytest.raises(ValueError, match="ended"):
        request("wholesale", 6, files, steps)


@pytest.mark.skipif(
    not all(k in os.environ for k in ("QWEN_ROOT", "UNIFIED_INCIDENT_WORKER")),
    reason="needs both local runtimes",
)
def test_live_group_update_and_budget():
    from qwen_model import digest

    policy = Policy(SEED, TEMPERATURE)
    frozen = digest(policy.net, False)
    initial = digest(policy.net, True)
    with IncidentWorker() as worker:
        lanes = rollout(worker, policy, scenario("train", 0), SEED)
        assert worker.stats()["saved"] == 0
        assert worker.stats()["turns"] == sum(len(l.steps) for l in lanes)
    assert len(lanes) == GROUP and all(l.steps[-1].reply["done"] for l in lanes)
    assert len({l.grade["reward"] for l in lanes}) > 1
    learn = Learner(policy, 1)
    result = learn.train(lanes)
    assert result["gradient"] > 0 and result["decisions"] >= GROUP * 4
    assert result["max_logp_error"] <= 2e-4 and result["clipped"] == 0
    assert digest(policy.net, False) == frozen and digest(policy.net, True) != initial
    with pytest.raises(ValueError, match="budget"):
        learn.train(lanes)
