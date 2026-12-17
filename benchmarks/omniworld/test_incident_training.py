import json
import os
from collections import Counter

import pytest

pytest.importorskip("torch")
pytest.importorskip("peft")
from chronolab_scenarios import SIZES, TIERS, scenario
from incident_rollout import GROUP, Lane, Step
from incident_training import SEED, UPDATES, checksum, group_record, run, schedule
from qwen_policy import Command
from training_curves import compare, generated_tokens


def test_protocol_balances_cases_and_depths():
    plan = schedule(SEED, UPDATES)
    assert plan == schedule(SEED, UPDATES)
    assert plan != schedule(SEED + 1, UPDATES)
    assert len({i for i, _ in plan}) == UPDATES
    assert len(plan) == UPDATES
    assert sorted(i for i, _ in schedule(SEED, SIZES["train"])) == list(range(SIZES["train"]))
    counts = Counter((scenario("train", i).tier, d) for i, d in plan)
    assert set(counts) == {(tier, d) for tier in TIERS for d in range(1, 4)}
    assert set(counts.values()) == {UPDATES // len(counts)}


@pytest.mark.parametrize("bad", [0, True, 1.5, SIZES["train"] + 1])
def test_reject_invalid_update_count(bad):
    with pytest.raises(ValueError):
        schedule(2, bad)


def test_repeated_prefix_counted_once():
    a = Step(Command("a", (1, 2, 3), ()), {"done": False})
    b = Step(Command("b", (4, 5), ()), {"done": True, "equity_cents": 42})
    lanes = [Lane([a, b], {"reward": 0.9}, 1) for _ in range(GROUP)]
    row = group_record(lanes)
    assert row["tokens"] == 3 + 2 * GROUP
    assert {e["tokens"] for e in row["episodes"]} == {5}
    assert generated_tokens([row]) == 3 + 2 * GROUP
    assert generated_tokens([row, row]) == 3 + 4 * GROUP
    assert (
        generated_tokens([row, group_record([Lane([b], {"reward": 0.9}, 0) for _ in range(GROUP)])])
        == 3 + 4 * GROUP
    )
    with pytest.raises(ValueError, match="token"):
        generated_tokens([row, dict(row, tokens=row["tokens"] + 1)])
    assert {e["equity"] for e in row["episodes"]} == {42}
    lanes[0].steps.pop()
    with pytest.raises(RuntimeError, match="terminal"):
        group_record(lanes)


def test_pair_exact_counts_and_reject_missing_cases():
    left = [{"case": i, "equity": 0, "reward": 0.9} for i in range(6)]
    right = [dict(item, reward=2.0, equity=20) for item in reversed(left)]
    assert compare(left, right) == {
        "new_solves": 6,
        "lost_solves": 0,
        "p_two_sided": 1 / 32,
        "paired_mean_equity_delta_cents": 20,
    }
    assert compare(right, left)["lost_solves"] == 6
    assert compare(left, left)["p_two_sided"] == 1
    with pytest.raises(ValueError, match="unpaired"):
        compare(left, right[:-1])
    with pytest.raises(ValueError, match="unpaired"):
        compare(left, left + [left[0]])


def test_prevent_overwrite_and_nonfinite_output(tmp_path):
    with pytest.raises(FileExistsError):
        run("base", tmp_path)
    with pytest.raises(ValueError):
        run("bad", tmp_path / "bad")
    assert not (tmp_path / "bad").exists()
    with pytest.raises(ValueError):
        checksum({"reward": float("nan")})


@pytest.mark.skipif(
    not all(k in os.environ for k in ("QWEN_ROOT", "UNIFIED_INCIDENT_WORKER")), reason="needs local runtimes"
)
def test_save_reopen_and_greedy_evaluation(tmp_path):
    where = tmp_path / "run"
    result = run("flat", where, updates=2, evaluations=2)
    assert result == json.loads((where / "result.json").read_text())
    assert (where / "adapter" / "adapter_model.safetensors").stat().st_size > 0
    assert result["adapter_before"] != result["adapter_after"]
    train = [json.loads(line) for line in (where / "train.jsonl").read_text().splitlines()]
    evaluation = [json.loads(line) for line in (where / "evaluation.jsonl").read_text().splitlines()]
    assert [row["stats"]["update"] for row in train] == [1, 2]
    assert [row["case"] for row in evaluation] == [0, 1]
    assert [row["case"] for row in train] == [case for case, _ in schedule(SEED, 2)]
    calls = sum(e["commands"] for row in train for g in row["groups"] for e in g["episodes"])
    assert result["calls"] == calls
    assert result["worker_end"]["turns"] == calls + sum(e["commands"] for e in evaluation)
    assert result["worker_end"]["saved"] == 0
    assert result["evaluation"]["solved"] == sum(e["reward"] == 2.0 for e in evaluation)


def test_exact_paired_success_check():
    from training_curves import compare

    failed = [{"case": i, "reward": 1.4, "equity": 100} for i in range(8)]
    solved = [{"case": i, "reward": 2.0, "equity": 150} for i in range(8)]
    result = compare(failed, solved[::-1])
    assert result == {
        "new_solves": 8,
        "lost_solves": 0,
        "p_two_sided": 2 / 256,
        "paired_mean_equity_delta_cents": 50.0,
    }
    assert compare(solved, solved)["p_two_sided"] == 1.0
    with pytest.raises(ValueError):
        compare(failed, solved[:-1])
    with pytest.raises(ValueError):
        compare(failed, solved + [solved[0]])
