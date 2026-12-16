"""Branchable veRL tool and replay-based reward manager."""

import asyncio
import json
import math
from dataclasses import dataclass, replace
from pathlib import Path
from uuid import uuid4

import torch
from verl.experimental.reward_loop.reward_manager import register
from verl.experimental.reward_loop.reward_manager.base import RewardManagerBase
from verl.tools.base_tool import BaseTool
from verl.tools.schemas import OpenAIFunctionToolSchema, ToolResponse

from . import World, WorldConfig


class _BadAction(ValueError):
    """Invalid model output. Infrastructure failures must propagate separately."""


@dataclass(frozen=True)
class _Episode:
    world: World
    observation: int
    steps: int = 0
    reward: float = 0.0
    terminated: bool = False
    truncated: bool = False

    def fork(self):
        return replace(self, world=self.world.fork())

    def response(self):
        return ToolResponse(
            text=json.dumps(
                {
                    "observation": self.observation,
                    "steps": self.steps,
                    "terminated": self.terminated,
                    "truncated": self.truncated,
                }
            )
        )


def _limit(config, name):
    value = config[name]
    if type(value) is not int or value < 1:
        raise ValueError(f"{name} must be a positive integer")
    return value


class _Task:
    def __init__(self, config):
        self.actions = _limit(config, "actions")
        if self.actions > 2**31:
            raise ValueError("actions must fit the nonnegative i32 space")
        self.max_steps = _limit(config, "max_steps")
        self.program = WorldConfig(fuel=config.get("fuel"), pages=config.get("pages")).compile(
            Path(config["module_path"]).read_bytes()
        )

    def start(self, seed):
        if type(seed) is not int or not 0 <= seed < 2**64:
            raise ValueError("invalid rollout seed")
        world = self.program.create()
        return _Episode(world, world.reset(seed=seed)[0])

    def apply(self, episode, actions):
        if (
            not isinstance(actions, list)
            or not actions
            or len(actions) > self.max_steps - episode.steps
            or any(type(x) is not int or not 0 <= x < self.actions for x in actions)
        ):
            raise _BadAction("invalid action sequence")
        current = episode.fork()
        delta = 0.0
        for action in actions:
            if current.terminated or current.truncated:
                raise _BadAction("episode has ended")
            obs, score, terminal, truncated, _ = current.world.step(action)
            total = current.reward + score
            delta += score
            if not math.isfinite(total) or not math.isfinite(delta):
                raise RuntimeError("episode reward overflow")
            steps = current.steps + 1
            current = _Episode(
                current.world,
                obs,
                steps,
                total,
                terminal,
                truncated or (steps == self.max_steps and not terminal),
            )
        return current, delta


class WasmerTool(BaseTool):
    """Call with an action sequence. Only the host can create or fork an instance."""

    def __init__(self, config, tool_schema=None):
        self._task = _Task(config)
        self._capacity = _limit(config, "max_instances")
        self._live = {}
        schema = tool_schema or OpenAIFunctionToolSchema.model_validate(
            {
                "type": "function",
                "function": {
                    "name": "wasmer_step",
                    "description": "Apply a sequence of discrete actions.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "actions": {
                                "type": "array",
                                "description": f"Nonempty list of integers from 0 through {self._task.actions - 1}.",
                            }
                        },
                        "required": ["actions"],
                    },
                },
            }
        )
        super().__init__(config, schema)

    def _store(self, instance_id, episode):
        key = uuid4().hex if instance_id is None else instance_id
        if type(key) is not str or not key or key in self._live:
            raise ValueError("invalid or duplicate instance id")
        if len(self._live) >= self._capacity:
            raise RuntimeError("instance capacity reached")
        self._live[key] = episode
        return key, episode.response()

    async def create(self, instance_id=None, **kwargs):
        seed = kwargs.get("create_kwargs", {}).get("seed", 0)
        return self._store(instance_id, await asyncio.to_thread(self._task.start, seed))

    async def branch(self, parent_id, instance_id=None):
        return self._store(instance_id, self._live[parent_id].fork())

    async def execute(self, instance_id, parameters, **kwargs):
        if not isinstance(parameters, dict) or parameters.keys() != {"actions"}:
            raise _BadAction("expected only actions")
        base = self._live[instance_id]
        actions = parameters["actions"]
        if not isinstance(actions, list) or len(actions) > self._task.max_steps:
            raise _BadAction("invalid action sequence")
        result, delta = await asyncio.to_thread(self._task.apply, base, actions.copy())
        if self._live.get(instance_id) is not base:
            raise RuntimeError("stale or released instance")
        self._live[instance_id] = result
        return result.response(), delta, {"steps": result.steps}

    async def calc_reward(self, instance_id, **kwargs):
        return self._live[instance_id].reward

    async def release(self, instance_id, **kwargs):
        self._live.pop(instance_id, None)


def _mask(data):
    responses = data.batch["responses"]
    width = responses.size(-1)
    attention = data.batch["attention_mask"]
    if (
        not width
        or attention.ndim != 2
        or responses.ndim != 2
        or attention.shape[-1] != data.batch["prompts"].size(-1) + width
    ):
        raise ValueError("invalid response dimensions")
    mask = attention[:, -width:]
    if not ((mask == 0) | (mask == 1)).all() or not mask.any(dim=1).all():
        raise ValueError("expected a nonempty binary response mask per row")
    return mask.bool()


@register("wasmer")
class WasmerRewardManager(RewardManagerBase):
    """Replay the decoded JSON action list on a fresh trusted world."""

    def __init__(
        self, config, tokenizer, compute_score=None, reward_router_address=None, reward_model_tokenizer=None
    ):
        settings = config.reward.custom_reward_function
        if settings.get("path") or reward_router_address or reward_model_tokenizer is not None:
            raise ValueError("Wasmer uses only the configured local guest for scoring")
        self._task = _Task(settings["reward_kwargs"])
        super().__init__(config, tokenizer, compute_score)

    def _score(self, ids, seed):
        text = self.tokenizer.decode(ids, skip_special_tokens=True)
        episode = self._task.start(seed)
        try:
            actions = json.loads(text)
        except (ValueError, RecursionError):
            actions = None
        try:
            final, _ = self._task.apply(episode, actions)
        except _BadAction:
            return {"reward_score": 0.0, "reward_extra_info": {"valid": False, "steps": 0}}
        return {"reward_score": final.reward, "reward_extra_info": {"valid": True, "steps": final.steps}}

    async def run_single(self, data):
        if len(data) != 1:
            raise ValueError("expected one response")
        mask = _mask(data)[0]
        ids = data.batch["responses"][0][mask].tolist()
        extra = data[0].non_tensor_batch.get("extra_info", {})
        return await asyncio.to_thread(self._score, ids, extra.get("wasmer_seed", 0))

    @classmethod
    def assemble_rm_scores(cls, data, scores):
        mask = _mask(data)
        values = torch.as_tensor(scores, device=mask.device, dtype=torch.float32)
        if values.shape != (len(data),) or not values.isfinite().all():
            raise ValueError("expected one finite reward per response")
        last = mask.size(1) - 1 - mask.flip(1).int().argmax(1)
        result = torch.zeros_like(mask, dtype=torch.float32)
        result[torch.arange(len(data), device=mask.device), last] = values
        return result
