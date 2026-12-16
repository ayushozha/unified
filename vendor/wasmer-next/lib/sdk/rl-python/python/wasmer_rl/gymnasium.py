"""Gymnasium bindings for the scalar Wasmer step and seeded reset exports."""

import gymnasium as gym
import numpy as np
from gymnasium import error
from gymnasium.vector import AutoresetMode, VectorEnv
from gymnasium.vector.utils import batch_space

from . import Pool, World

_I32 = np.iinfo(np.int32)
_MAX_SEED = np.iinfo(np.uint64).max


def _seed(value):
    if value is None:
        return 0
    if type(value) is not int or not 0 <= value <= _MAX_SEED:
        raise ValueError("expected a nonnegative 64-bit integer seed")
    return value


def _spaces(actions):
    if type(actions) is not int or not 1 <= actions <= _I32.max + 1:
        raise ValueError("action count must fit the nonnegative i32 range")
    return gym.spaces.Discrete(actions), gym.spaces.Discrete(2**32, start=_I32.min)


class WorldEnv(gym.Env):
    """A private branch with integer actions and signed 32-bit observations."""

    metadata = {"render_modes": []}

    def __init__(self, world: World, actions: int):
        self.action_space, self.observation_space = _spaces(actions)
        self._world = world.fork()
        self._needs_reset = True

    def reset(self, *, seed=None, options=None):
        if self._world is None:
            raise error.ClosedEnvironmentError()
        obs, info = self._world.reset(seed=_seed(seed))
        super().reset(seed=seed)
        self._needs_reset = False
        return obs, info

    def step(self, action):
        if self._world is None:
            raise error.ClosedEnvironmentError()
        if self._needs_reset:
            raise error.ResetNeeded()
        if isinstance(action, bool) or not self.action_space.contains(action):
            raise error.InvalidAction("expected a discrete action")
        result = self._world.step(int(action))
        self._needs_reset = result[2] or result[3]
        return result

    def render(self):
        return None

    def close(self):
        self._world = None


class WorldVectorEnv(VectorEnv):
    """Independent parallel worlds with explicit masked resets after a stop."""

    metadata = {"render_modes": [], "autoreset_mode": AutoresetMode.DISABLED}
    autoreset_mode = AutoresetMode.DISABLED

    def __init__(self, world: World, actions: int, num_envs: int, *, workers=None):
        self.single_action_space, self.single_observation_space = _spaces(actions)
        self._pool = Pool(world, num_envs, workers=workers)
        self.num_envs = len(self._pool)
        self.action_space = batch_space(self.single_action_space, self.num_envs)
        self.observation_space = batch_space(self.single_observation_space, self.num_envs)
        self._obs = None
        self._needs_reset = np.ones(self.num_envs, dtype=bool)

    def reset(self, *, seed=None, options=None):
        if self.closed:
            raise error.ClosedEnvironmentError()
        mask = (options or {}).get("reset_mask", np.ones(self.num_envs, dtype=bool))
        if not isinstance(mask, np.ndarray) or mask.dtype != np.bool_:
            raise TypeError("reset_mask must be a boolean array")
        if mask.shape != (self.num_envs,) or not mask.any():
            raise ValueError("reset_mask must select at least one environment")
        if self._obs is None and not mask.all():
            raise error.ResetNeeded("initial reset must include every environment")
        if isinstance(seed, list):
            if len(seed) != self.num_envs:
                raise ValueError("expected one seed per environment")
            seeds = [_seed(s) for s in seed]
        elif seed is None:
            seeds = [0] * self.num_envs
        else:
            start = _seed(seed)
            seeds = [_seed(start + i) for i in range(self.num_envs)]
        results = self._pool.reset_batch([s if m else None for s, m in zip(seeds, mask, strict=True)])
        if isinstance(seed, int):
            super().reset(seed=seed)
        if self._obs is None:
            self._obs = np.empty(self.num_envs, dtype=np.int64)
        for i, result in enumerate(results):
            if result is not None:
                self._obs[i] = result[0]
        self._needs_reset[mask] = False
        return self._obs.copy(), {}

    def step(self, actions):
        if self.closed:
            raise error.ClosedEnvironmentError()
        if self._needs_reset.any():
            raise error.ResetNeeded("reset every finished environment before stepping")
        values = np.asarray(actions)
        if values.dtype.kind not in "iu" or not self.action_space.contains(values):
            raise error.InvalidAction("expected one discrete action per environment")
        rows = self._pool.step_batch(values.tolist())
        obs, rewards, terminated, truncated, infos = zip(*rows, strict=True)
        self._obs = np.asarray(obs, dtype=np.int64)
        self._needs_reset = np.logical_or(terminated, truncated)
        info = {"step": np.asarray([d["step"] for d in infos], dtype=np.uint64),
                "_step": np.ones(self.num_envs, dtype=bool)}
        return (self._obs.copy(), np.asarray(rewards), np.asarray(terminated),
                np.asarray(truncated), info)

    def render(self):
        return (None,) * self.num_envs

    def close_extras(self, **kwargs):
        self._pool = None
        self._obs = None
