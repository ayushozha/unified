"""PettingZoo-style environments whose agents are Python guests in separate sandboxes."""

import os
from pathlib import Path

import pytest
from wasmer_rl.multi_agent import CycleWorlds, Grant, ParallelWorlds, full_mesh

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
PYTHON = ROOT / "examples/python--python@3.13.5.webc"
WORLDS = Path(__file__).resolve().parents[2] / "multi-agent/examples/worlds"


def build(kind, name, count, **options):
    source = (WORLDS / f"{name}.py").read_text()
    agents = {f"agent_{i}": f"{source}\nmain(Agent)\n" for i in range(count)}
    options.setdefault("grants", full_mesh(agents))
    return kind(PYTHON.read_bytes(), f"{source}\nmain(Referee)\n", agents, **options)


def play(env, seed):
    env.reset(seed=seed)
    steps = []
    while env.agents:
        env.step({agent: 1 + i % 3 for i, agent in enumerate(env.agents)})
        steps.append(env.last_step)
    return steps


def test_parallel_episode_follows_the_convention_and_replays():
    with build(ParallelWorlds, "scramble", 3) as env:
        assert env.possible_agents == ["agent_0", "agent_1", "agent_2"] and env.agents == []
        observations, infos = env.reset(seed=4)
        assert observations == dict.fromkeys(env.agents, 3)
        assert infos == {agent: {} for agent in env.agents}
        with pytest.raises(ValueError):
            env.step({"agent_0": 1})
        columns = env.step(dict.fromkeys(env.agents, 2))
        assert all(list(column) == env.possible_agents for column in columns)
        observations, rewards, terminated, truncated, infos = columns
        # A stock of 3 for claims of 2: the first two in the seeded order get it.
        order = env.last_step["order"]
        assert [observations[a] for a in order] == [2, 1, 0]
        assert sum(rewards.values()) == pytest.approx(0)
        assert not any(terminated.values()) and not any(truncated.values())
        assert infos[order[0]] == {"won": 2}
        first = play(env, 4)
        assert play(env, 4) == first and play(env, 5) != first
        assert len(first) == 5 and env.num_agents == 0 and env.max_num_agents == 3
        assert env.step({}) == ({}, {}, {}, {}, {})
    with pytest.raises(RuntimeError):
        env.reset(seed=1)
    env.close()


def test_cycle_episode_ends_with_dead_steps():
    moves = iter([2, 3, 1, 3, 1])
    seen, finals = [], {}
    with build(CycleWorlds, "nim", 2) as env:
        env.reset(seed=0)
        for agent in env.agent_iter():
            observation, reward, terminated, truncated, _ = env.last()
            seen.append((agent, observation))
            if terminated or truncated:
                finals[agent] = reward
                with pytest.raises(ValueError):
                    env.step(1)
                env.step(None)
            else:
                env.step(next(moves))
        assert env.agents == [] and env.agent_selection is None
        with pytest.raises(ValueError):
            env.step(1)
    assert finals == {"agent_0": 1.0, "agent_1": -1.0}
    assert seen[:5] == [("agent_0", 10), ("agent_1", 8), ("agent_0", 5), ("agent_1", 4), ("agent_0", 1)]


def test_without_grants_nothing_is_reached():
    with build(ParallelWorlds, "scramble", 2, grants=[Grant("agent_0", "referee")]) as env:
        env.reset(seed=1)
        _, _, _, truncated, infos = env.step({"agent_0": 1, "agent_1": 1})
        assert truncated == {"agent_0": True, "agent_1": True}
        assert all("PermissionError" in info["message"] for info in infos.values())
        assert env.agents == []


def test_bad_configuration_is_refused():
    with pytest.raises(ValueError):
        build(ParallelWorlds, "nim", 2, grants=[Grant("agent_0", "nobody")])
    with pytest.raises(ValueError):
        build(ParallelWorlds, "nim", 2, grants=[Grant("agent_0", "agent_1", transport="icmp")])
    with pytest.raises(ValueError):
        build(ParallelWorlds, "nim", 2, step_timeout=0)
    with pytest.raises(ValueError):
        build(ParallelWorlds, "nim", 0)
