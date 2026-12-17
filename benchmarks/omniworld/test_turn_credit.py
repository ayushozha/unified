import os
from dataclasses import replace

import pytest

pytest.importorskip("torch")
pytest.importorskip("peft")

from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker
from incident_grpo import SEED, TEMPERATURE, Learner, advantages, turn_credit
from incident_rollout import GROUP, Lane, Step, rollout
from qwen_policy import Choice, Command, Node, Policy


def group():
    first = Node((5, 6), (10, 11))
    prefix = Step(Command("sql", (1,), ()), {"done": False})
    future = Step(Command("submit", (12,), (Choice(Node((11,), (12, 13)), 0, -0.8),)), {"done": True})
    lanes = []
    for i, reward in enumerate([0, 2, 0, 2, 1, 2, 1, 2]):
        select = i // 4
        decision = Choice(first, select, -0.7)
        after = Choice(Node((5, 6, first.legal[select]), (9, 10)), 0, -0.9)
        op = Command(str(select), (first.legal[select], 9), (decision, after))
        lanes.append(Lane([prefix, Step(op, {"done": False}), future], {"reward": reward}, 1))
    return lanes


def test_action_means_keep_frequency_and_all_branch_tokens():
    lanes = group()
    choices, values = turn_credit(lanes)
    assert values == [1.0] * 4 + [1.5] * 4
    assert all(credit < 0 for credit in advantages(values)[:4])
    for lane, relevant in zip(lanes, choices, strict=True):
        assert relevant == lane.steps[1].command.choices
        assert len(relevant) == 2
    lanes[-1].steps[1] = lanes[0].steps[1]
    assert turn_credit(lanes)[1] == [1.2] * 4 + [4 / 3] * 3 + [1.2]


def test_variable_outcomes_on_a_single_action_are_not_relative_credit():
    lanes = group()
    for lane in lanes:
        lane.steps[1] = lanes[0].steps[1]
    assert not advantages(turn_credit(lanes)[1]).any()


@pytest.mark.parametrize(
    "fault", ["short", "flat", "grade", "nan", "terminal", "unrelated", "different", "no_pick", "context"]
)
def test_reject_broken_branch_group(fault):
    lanes = group()
    lane = lanes[-1]
    if fault == "short":
        lanes.pop()
    elif fault == "flat":
        lanes[0].prefix = 0
    elif fault == "grade":
        lane.grade = None
    elif fault == "nan":
        lane.grade["reward"] = float("nan")
    elif fault == "terminal":
        lane.steps.pop()
    elif fault == "unrelated":
        lane.steps[0] = replace(lane.steps[0])
    elif fault == "different":
        lane.prefix = 2
    else:
        choices = () if fault == "no_pick" else (Choice(Node((7,), (10, 11)), 0, -0.7),)
        lane.steps[1] = Step(replace(lane.steps[1].command, choices=choices), {})
    with pytest.raises(ValueError):
        turn_credit(lanes)


@pytest.mark.skipif(
    not all(k in os.environ for k in ("QWEN_ROOT", "UNIFIED_INCIDENT_WORKER")),
    reason="needs worker and local model",
)
def test_live_local_credit():
    policy = Policy(SEED, TEMPERATURE)
    with IncidentWorker() as worker:
        lanes = rollout(worker, policy, scenario("train", 3), SEED, fork=2)
        assert not worker.stats()["saved"]
    choices, values = turn_credit(lanes)
    assert len(choices) == len(values) == GROUP
    stats = Learner(policy, 1).train_turn(lanes)
    assert stats["decisions"] == sum(len(items) for items in choices)
    assert stats["max_logp_error"] <= 2e-4
    assert stats["gradient"] > 0
