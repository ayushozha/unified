"""Integration checks against the optional Gymnasium extra and real guests."""

from pathlib import Path

import pytest

gym = pytest.importorskip("gymnasium")
np = pytest.importorskip("numpy")

from gymnasium.utils.env_checker import check_env
from wasmer_rl import World
from wasmer_rl.gymnasium import WorldEnv, WorldVectorEnv

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"


@pytest.fixture
def world():
    return World.create(SOURCE.read_bytes())


def test_gymnasium_checker_and_wrappers(world):
    env = WorldEnv(world, actions=2)
    check_env(env, skip_render_check=True)
    limited = gym.wrappers.TimeLimit(env, max_episode_steps=2)
    assert limited.reset(seed=30) == (30, {})
    assert limited.step(np.int32(1))[2:4] == (False, False)
    assert limited.step(0)[2:4] == (False, True)
    limited.close()


def test_scalar_validation_and_lifecycle(world):
    env = WorldEnv(world, actions=4)
    with pytest.raises(gym.error.ResetNeeded):
        env.step(1)
    assert env.reset(seed=2**64 - 1) == (-1, {})
    assert env.observation_space.contains(-1)
    for action in (True, 1.5, -1, 4, 2**32):
        with pytest.raises(gym.error.InvalidAction):
            env.step(action)
    with pytest.raises(ValueError):
        env.reset(seed=-1)
    with pytest.raises(RuntimeError):
        env.reset(seed=99)
    assert env.step(1)[0] == 0
    assert env.step(2)[2:4] == (True, False)
    with pytest.raises(gym.error.ResetNeeded):
        env.step(1)
    env.close()
    env.close()
    with pytest.raises(gym.error.ClosedEnvironmentError):
        env.reset()


def test_vector_masked_reset_and_isolated_observations(world):
    env = WorldVectorEnv(world, 4, 3)
    assert env.metadata["autoreset_mode"] == gym.vector.AutoresetMode.DISABLED
    options = {"reset_mask": np.array([False, True, True])}
    with pytest.raises(gym.error.ResetNeeded):
        env.reset(options=options)
    obs, info = env.reset(seed=5)
    assert obs.tolist() == [5, 6, 7] and info == {}
    assert env.observation_space.contains(obs)
    obs, rew, term, trunc, info = env.step(np.array([1, 2, 3]))
    assert obs.tolist() == [6, 8, 10]
    assert rew.tolist() == [1, 2, 3] and rew.dtype == np.float64
    assert term.tolist() == [False, True, False]
    assert trunc.tolist() == [False, False, True]
    assert info["step"].tolist() == [1, 1, 1] and info["_step"].all()
    obs[:] = -100
    term[:] = False
    with pytest.raises(gym.error.ResetNeeded):
        env.step([1, 1, 1])
    obs, _ = env.reset(seed=[99, 7, None], options=options)
    assert "reset_mask" in options
    assert obs.tolist() == [6, 7, 0]
    assert env.step([1, 1, 1])[4]["step"].tolist() == [2, 1, 1]
    env.close()
    env.close()
    with pytest.raises(gym.error.ClosedEnvironmentError):
        env.step([0, 0, 0])


def test_vector_failed_inputs_preserve_all_lanes(world):
    env = WorldVectorEnv(world, 4, 2)
    env.reset(seed=2)
    for seed in ([-1, 1], [1], 2**64 - 1):
        with pytest.raises(ValueError):
            env.reset(seed=seed)
    for mask in ([True, True], np.zeros(2, dtype=bool), np.ones(1, dtype=bool), np.ones(2)):
        with pytest.raises((TypeError, ValueError)):
            env.reset(options={"reset_mask": mask})
    for actions in ([1], [1, 9], [1.0, 1.0], [[0, 0]]):
        with pytest.raises(gym.error.InvalidAction):
            env.step(actions)
    with pytest.raises(RuntimeError, match="environment 1"):
        env.reset(seed=[8, 99])
    assert env.step([1, 1])[0].tolist() == [3, 4]
    env.close()
