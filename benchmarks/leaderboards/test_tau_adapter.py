import json
import os
from pathlib import Path

import pytest
import tau_adapter as tau

STOP = {"name": "respond", "kwargs": {"content": "Thank you."}, "reply": "###STOP###"}
ASK = {"name": "calculate", "kwargs": {"expression": "3 + 4"}}


@pytest.mark.parametrize(
    "domain,index", [("airline", -1), ("retail", True), ("airline", 50), ("retail", 115), ("other", 0)]
)
def test_index(domain, index):
    with pytest.raises(ValueError):
        tau.request(domain, index)


@pytest.mark.parametrize(
    "steps",
    [
        [],
        [ASK] * 65,
        [{}],
        [dict(STOP, reply=False)],
        [dict(ASK, reply="stop")],
        [dict(ASK, kwargs={"expression": "3**4"})],
        [dict(STOP, kwargs={"x": True})],
    ],
)
def test_transcript_boundaries(steps):
    with pytest.raises((TypeError, ValueError)):
        tau.request("retail", 0, steps)


@pytest.mark.parametrize(
    "bad",
    [
        [],
        [{"observations": ["ok"], "done": True, "reward": None}],
        [{"observations": [], "done": True, "reward": 1}],
        [{"observations": ["ok"], "done": False, "reward": 0}],
        [{"observations": ["ok"], "done": True, "reward": True}],
    ],
)
def test_no_partial_rewards(bad):
    with pytest.raises(RuntimeError):
        tau.run(lambda *_: json.dumps(bad), [tau.request("airline", 0, [ASK])])


@pytest.mark.skipif("UNIFIED_TASK_CACHE" not in os.environ, reason="prepare tau-bench assets first")
def test_reference_writes_and_output_checks():
    from wasix_image import python_image

    with python_image(tau.BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        tau.install(execute, Path(os.environ["UNIFIED_TASK_CACHE"]))
        setup = tau.run(execute, [tau.request("airline", 49), tau.request("retail", 114)])
        assert [len(r["agent"]["tools"]) for r in setup] == [14, 16]
        for r in setup:
            assert r["simulator"]["instruction"] and r["simulator"]["instruction"] not in json.dumps(
                r["agent"]
            )
            assert set(r["agent"]) == {"policy", "rules", "tools"}
        # Test fixtures only. The production command never returns task answers.
        airline, retail, outputs = json.loads(
            execute("""import json
sys.path.insert(0,'/workspace')
from tau_bench.envs.airline.tasks_test import TASKS
from tau_bench.envs.retail.tasks_test import TASKS_TEST
print(json.dumps([[a.model_dump() for a in TASKS[0].actions],
                  [a.model_dump() for a in TASKS_TEST[0].actions],
                  TASKS_TEST[24].outputs]))
""")
        )
        assert airline and retail and outputs
        for domain, actions in [("airline", airline), ("retail", retail)]:
            positive = tau.request(domain, 0, [*actions, STOP])
            negative = tau.request(domain, 0, [STOP])
            grades = tau.run(execute, [positive, negative, positive])
            assert [r["reward"] for r in grades] == [1, 0, 1]
            assert grades[0] == grades[2]
            assert all(r["done"] for r in grades)
        spoken = dict(STOP, kwargs={"content": " ".join(outputs)})
        with_answer, without_answer = tau.run(
            execute, [tau.request("retail", 24, [spoken]), tau.request("retail", 24, [STOP])]
        )
        assert with_answer["reward"] == 1 and without_answer["reward"] == 0
        handoff = {"name": "transfer_to_human_agents", "kwargs": {"summary": "needs help"}}
        partial, terminal = tau.run(
            execute, [tau.request("retail", 0, [ASK]), tau.request("airline", 12, [handoff])]
        )
        assert partial == {"done": False, "reward": None, "observations": ["7.0"]}
        assert terminal["done"] and terminal["observations"] == ["Transfer successful"]
        with pytest.raises(RuntimeError, match="action after termination"):
            tau.run(execute, [tau.request("retail", 0, [STOP, ASK])])
