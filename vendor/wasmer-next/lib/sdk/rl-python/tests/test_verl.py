"""veRL tool and reward-loop contracts on CPU with the actual framework loaders."""

import asyncio
import json
import threading
from pathlib import Path

import pytest

pytest.importorskip("verl")
import numpy as np
import torch
from omegaconf import OmegaConf
from tokenizers import Tokenizer
from tokenizers.models import WordLevel
from verl import DataProto
from verl.tools.base_tool import BaseTool
from verl.tools.tool_registry import initialize_tools_from_config
from verl.trainer.ppo.reward import load_reward_manager
from wasmer_rl.verl import WasmerRewardManager, WasmerTool

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"
OPTIONS = {"type": "native", "module_path": str(SOURCE), "actions": 4, "max_steps": 4, "max_instances": 2}


def test_real_tool_loader_and_fork(tmp_path):
    path = tmp_path / "tools.yaml"
    OmegaConf.save(
        OmegaConf.create({"tools": [{"class_name": "wasmer_rl.verl.WasmerTool", "config": OPTIONS}]}), path
    )
    (tool,) = initialize_tools_from_config(path)
    assert isinstance(tool, BaseTool)
    assert tool.get_openai_tool_schema().function.parameters.required == ["actions"]

    async def run():
        root, r = await tool.create("a", create_kwargs={"seed": 7})
        assert json.loads(r.text)["observation"] == 7
        await tool.execute(root, {"actions": [1]})
        child, r = await tool.branch(root)
        assert json.loads(r.text)["steps"] == 1
        with pytest.raises(RuntimeError, match="capacity"):
            await tool.branch(root)
        with pytest.raises(ValueError, match="duplicate"):
            await tool.create(root)
        a, b = await asyncio.gather(
            tool.execute(root, {"actions": [1, 2]}), tool.execute(child, {"actions": [0, 0, 1]})
        )
        assert a[1:] == (3, {"steps": 3}) and json.loads(a[0].text)["terminated"]
        assert b[1:] == (1, {"steps": 4}) and json.loads(b[0].text)["truncated"]
        assert await tool.calc_reward(root) == 4
        assert await tool.calc_reward(child) == 2
        await tool.release(root)
        await tool.release(root)
        assert await tool.calc_reward(child) == 2
        with pytest.raises(KeyError):
            await tool.calc_reward(root)
        await tool.release(child)

    asyncio.run(run())


def test_invalid_sequences_preserve_state():
    tool = WasmerTool(OPTIONS)

    async def run():
        key, _ = await tool.create()
        for value in ([], None, 1, [True], [1.0], [2, 1], [3, 0], [9], [-1], [0] * 5):
            with pytest.raises(ValueError):
                await tool.execute(key, {"actions": value})
        with pytest.raises(ValueError):
            await tool.execute(key, {"actions": [1], "seed": 9})
        assert await tool.calc_reward(key) == 0
        resp, _, _ = await tool.execute(key, {"actions": [1, 3]})
        assert json.loads(resp.text) == {"steps": 2, "observation": 4, "truncated": True, "terminated": False}
        with pytest.raises(ValueError):
            await tool.execute(key, {"actions": [0]})
        await tool.release(key)
        with pytest.raises(RuntimeError):
            await tool.create(key, create_kwargs={"seed": 99})
        with pytest.raises(ValueError):
            await tool.create(key, create_kwargs={"seed": False})

    asyncio.run(run())


@pytest.mark.parametrize("end", ["cancel", "replace", "compete"])
def test_no_late_commit(monkeypatch, end):
    tool = WasmerTool(OPTIONS)
    entered = threading.Event()
    blocked = threading.Event()
    original = tool._task.apply

    def delayed(base, actions):
        if actions == [1]:
            entered.set()
            if not blocked.wait(4):
                raise TimeoutError("test deadline")
        return original(base, actions)

    monkeypatch.setattr(tool._task, "apply", delayed)

    async def run():
        key, _ = await tool.create("same")
        task = asyncio.create_task(tool.execute(key, {"actions": [1]}))
        try:
            assert await asyncio.to_thread(entered.wait, 3)
            if end == "replace":
                await tool.release(key)
                await tool.create(key)
            elif end == "compete":
                await tool.execute(key, {"actions": [0]})
            else:
                task.cancel()
        finally:
            blocked.set()
        with pytest.raises(asyncio.CancelledError if end == "cancel" else RuntimeError):
            await task
        assert await tool.calc_reward(key) == 0
        await tool.release(key)

    asyncio.run(run())


def batch(ids, masks, seed=5):
    count = len(ids)
    prompt = torch.ones(count, 2, dtype=torch.long)
    return DataProto.from_dict(
        tensors={
            "prompts": prompt,
            "responses": torch.tensor(ids),
            "attention_mask": torch.cat((prompt, torch.tensor(masks)), dim=1),
        },
        non_tensors={"extra_info": np.array([{"wasmer_seed": seed, "score": 900}] * count, dtype=object)},
    )


def manager():
    config = OmegaConf.create(
        {
            "reward": {
                "reward_manager": {"source": "register", "name": "wasmer"},
                "custom_reward_function": {"reward_kwargs": OPTIONS},
            }
        }
    )
    tokenizer = Tokenizer(
        WordLevel({"padding": 0, "[1,2]": 1, "[0]": 2, "[true]": 3, "broken": 4, "[2,0]": 5})
    )
    return load_reward_manager(config, tokenizer)


def test_reward_loop_and_padding():
    async def run():
        m = manager()
        assert type(m) is WasmerRewardManager
        data = batch([[0, 1, 0], [2, 0, 0]], [[0, 1, 0], [1, 0, 0]])
        with pytest.raises(ValueError):
            await m.run_single(data)
        results = await asyncio.gather(m.run_single(data[:1]), m.run_single(data[1:]))
        assert results[0] == {"reward_score": 3, "reward_extra_info": {"valid": True, "steps": 2}}
        assert results[1] == {"reward_score": 0, "reward_extra_info": {"valid": True, "steps": 1}}
        assert m.assemble_rm_scores(data, [3, -1]).tolist() == [[0, 3, 0], [-1, 0, 0]]
        for scores in ([0], [float("inf"), 0]):
            with pytest.raises(ValueError):
                m.assemble_rm_scores(data, scores)

    asyncio.run(run())


def test_invalid_model_output_is_not_an_infrastructure_error():
    async def run():
        m = manager()
        for token in (3, 4, 5):
            score = await m.run_single(batch([[token]], [[1]]))
            assert score == {"reward_score": 0, "reward_extra_info": {"valid": False, "steps": 0}}
        with pytest.raises(RuntimeError):
            await m.run_single(batch([[1]], [[1]], seed=99))
        for mask in (0, 2):
            bad = batch([[1]], [[mask]])
            with pytest.raises(ValueError):
                await m.run_single(bad)
            with pytest.raises(ValueError):
                m.assemble_rm_scores(bad, [1.0])

    asyncio.run(run())
