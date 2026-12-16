"""Per-rollout Wasmer environment for Hugging Face TRL's GRPOTrainer."""

import json
import math

from .gymnasium import WorldEnv


class WasmerEnvironment:
    """One independent rollout. TRL exposes step as the only model tool."""

    def __init__(self, world, *, actions: int, max_turns: int):
        if type(max_turns) is not int or max_turns < 1:
            raise ValueError("max_turns must be a positive integer")
        self._template = world.fork()
        self._actions = actions
        self._max_turns = max_turns
        self._env = None

    def reset(self, *, seed=0, **_):
        """TRL passes all dataset fields and appends this observation to the user message."""
        self._env = None
        fresh = WorldEnv(self._template, self._actions)
        observation, _ = fresh.reset(seed=seed)
        self._total = 0.0
        self._turns = 0
        self._done = False
        self._env = fresh
        return "\n" + json.dumps(
            {"observation": observation, "actions": self._actions, "max_turns": self._max_turns}
        )

    def step(self, action: int) -> str:
        """Apply one action to the current environment and return its next state.

        Args:
            action: Integer action starting at zero and smaller than the action count.
        """
        if self._env is None or self._done:
            raise RuntimeError("a fresh reset is required")
        if type(action) is not int or not self._env.action_space.contains(action):
            raise ValueError("invalid discrete action")
        # TRL can return a tool exception to the model. Never score a failed guest.
        env, self._env = self._env, None
        observation, reward, terminated, truncated, _ = env.step(action)
        self._total += reward
        if not math.isfinite(self._total):
            raise RuntimeError("non-finite episode reward")
        self._turns += 1
        truncated = truncated or (not terminated and self._turns >= self._max_turns)
        self._done = terminated or truncated
        self._env = env
        return json.dumps(
            {"observation": observation, "reward": reward, "terminated": terminated, "truncated": truncated}
        )

    def get_reward(self) -> float:
        """Called once per training sample, including early model stops."""
        if self._env is None:
            raise RuntimeError("no valid rollout to score")
        return self._total
