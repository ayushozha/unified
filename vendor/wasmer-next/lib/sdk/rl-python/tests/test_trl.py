"""Trainer APIs and scoring under reset, truncation, and guest failure."""

import inspect
import json
from importlib import import_module
from pathlib import Path

import pytest
from wasmer_rl import Program

pytest.importorskip("gymnasium")
Environment = import_module("wasmer_rl.trl").WasmerEnvironment
EPISODE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"


@pytest.fixture(scope="module")
def program():
    return Program(EPISODE.read_bytes())


def test_isolated_multi_turn_and_reset(program):
    template = program.create()
    template.reset(seed=4)
    left = Environment(template, actions=8, max_turns=2)
    right = Environment(template, actions=8, max_turns=2)
    assert json.loads(left.reset(seed=8, prompt=[{"role": "user", "content": "left"}])) == {
        "observation": 8,
        "actions": 8,
        "max_turns": 2,
    }
    assert json.loads(right.reset(seed=9))["observation"] == 9
    assert json.loads(left.step(4)) == {
        "observation": 12,
        "reward": 4.0,
        "terminated": False,
        "truncated": False,
    }
    assert json.loads(left.step(1))["truncated"]
    assert left.get_reward() == left.get_reward() == 5.0
    assert right.get_reward() == 0.0
    assert json.loads(right.step(5))["observation"] == 14
    assert template.step(0)[0] == 4
    with pytest.raises(RuntimeError, match="reset"):
        left.step(1)
    assert json.loads(left.reset(seed=0))["observation"] == 0
    assert left.get_reward() == 0 and right.get_reward() == 5


@pytest.mark.parametrize("action,flags", [(2, (True, False)), (3, (False, True))])
def test_guest_finish(program, action, flags):
    env = Environment(program.create(), actions=4, max_turns=1)
    env.reset()
    result = json.loads(env.step(action))
    assert (result["terminated"], result["truncated"]) == flags
    assert env.get_reward() == action
    with pytest.raises(RuntimeError):
        env.step(0)


@pytest.mark.parametrize("bad", [True, -1, 4, 1.5, None, "1"])
def test_invalid_model_action_not_counted(program, bad):
    env = Environment(program.create(), actions=4, max_turns=1)
    env.reset()
    with pytest.raises(ValueError):
        env.step(bad)
    assert env.get_reward() == 0
    assert json.loads(env.step(1))["truncated"]


def test_failed_reset_never_reuses_score(program):
    env = Environment(program.create(), actions=8, max_turns=3)
    with pytest.raises(RuntimeError):
        env.get_reward()
    env.reset()
    env.step(7)
    for invalid, error in ((99, RuntimeError), (-1, ValueError), (True, ValueError)):
        with pytest.raises(error):
            env.reset(seed=invalid)
        with pytest.raises(RuntimeError):
            env.get_reward()
        with pytest.raises(RuntimeError):
            env.step(1)
    env.reset(seed=8)
    assert env.get_reward() == 0


@pytest.mark.parametrize("instruction", ["unreachable", "f64.const nan", "f64.const 1e308"])
def test_faults_are_not_zero_reward(instruction):
    code = f"""(module
      (memory (export "memory") 1)
      (func (export "reset") (param i64) (result i32) i32.const 0)
      (func (export "step") (param i32) (result i32 f64 i32 i32)
        i32.const 0 {instruction} i32.const 0 i32.const 0))"""
    env = Environment(Program(code.encode()).create(), actions=2, max_turns=3)
    env.reset()
    if instruction.endswith("1e308"):
        env.step(0)
    with pytest.raises(RuntimeError):
        env.step(1)
    with pytest.raises(RuntimeError, match="valid rollout"):
        env.get_reward()
    env.reset()
    assert env.get_reward() == 0


@pytest.mark.parametrize("limit", [0, -1, False, "3"])
def test_bad_turn_limits(program, limit):
    with pytest.raises(ValueError):
        Environment(program.create(), actions=2, max_turns=limit)


def test_trl_tool_discovery(program):
    tools = pytest.importorskip("transformers.utils")
    env = Environment(program.create(), actions=3, max_turns=2)
    names = [n for n, _ in inspect.getmembers(Environment, inspect.isfunction) if not n.startswith("_")]
    assert names == ["get_reward", "reset", "step"]
    schema = tools.get_json_schema(env.step)["function"]
    assert schema["name"] == "step"
    assert schema["parameters"]["required"] == ["action"]
    assert schema["parameters"]["properties"]["action"]["type"] == "integer"
