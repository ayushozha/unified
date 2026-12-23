"""Multi-agent environments with one sandbox per agent, after PettingZoo's two APIs.

`ParallelWorlds` follows `pettingzoo.ParallelEnv` (all agents move at once) and
`CycleWorlds` follows `pettingzoo.AECEnv` (one agent moves at a time). Neither needs
PettingZoo installed. Guest programs are described in `lib/sdk/multi-agent/README.md`.
"""

import json
from datetime import timedelta
from typing import NamedTuple

from ._native import AgentWorlds

SERVICE_PORT = 7000
REFEREE = "referee"


class Grant(NamedTuple):
    """Lets world `source` reach `port` of world `target`."""

    source: str
    target: str
    port: int = SERVICE_PORT
    transport: str = "udp"


def full_mesh(agents):
    """Grants for agents that may message the referee and each other."""
    return [Grant(a, b) for a in agents for b in (REFEREE, *agents) if a != b]


class _Worlds:
    metadata = {"render_modes": []}
    render_mode = None

    def __init__(self, package, referee, agents, *, grants=(), step_timeout=30.0,
                 start_timeout=300.0, observation_spaces=None, action_spaces=None):
        """`package` is a Python WebC, `referee` and the values of `agents` are guest source.

        A world reaches only what `grants` name. Spaces are the caller's to describe.
        """
        self.possible_agents = list(agents)
        self.agents = []
        self.observation_spaces = dict(observation_spaces or {})
        self.action_spaces = dict(action_spaces or {})
        # The last step as the coordinator reported it: order, messages, denials, digest.
        self.last_step = None
        self._worlds = AgentWorlds(package, referee, list(agents.items()),
                                   [tuple(g) for g in grants],
                                   timedelta(seconds=step_timeout),
                                   timedelta(seconds=start_timeout))

    @property
    def num_agents(self):
        return len(self.agents)

    @property
    def max_num_agents(self):
        return len(self.possible_agents)

    @property
    def unwrapped(self):
        return self

    def observation_space(self, agent):
        return self.observation_spaces[agent]

    def action_space(self, agent):
        return self.action_spaces[agent]

    def _reset(self, seed):
        self.agents = []
        self.last_step = None
        observations = json.loads(self._worlds.reset(seed))
        self.agents = list(self.possible_agents)
        return observations

    def _step(self, actions):
        self.last_step = json.loads(self._worlds.step(json.dumps(actions, allow_nan=False)))
        return self.last_step["agents"]

    def render(self):
        return None

    def close(self):
        self.agents = []
        self._worlds.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class ParallelWorlds(_Worlds):
    """All live agents act in every step.

    With a seed, messages are delivered in an order the seed fixes. Without one the order
    is the host's.
    """

    def reset(self, seed=None, options=None):
        observations = self._reset(seed)
        return observations, {agent: {} for agent in self.agents}

    def step(self, actions):
        if set(actions) != set(self.agents):
            raise ValueError("expected one action for every live agent")
        if not actions:
            return {}, {}, {}, {}, {}
        results = self._step(actions)
        fields = ("observation", "reward", "terminated", "truncated", "info")
        columns = tuple({a: results[a][f] for a in self.agents} for f in fields)
        _, _, terminated, truncated, _ = columns
        self.agents = [a for a in self.agents if not (terminated[a] or truncated[a])]
        return columns


class CycleWorlds(_Worlds):
    """One agent acts in each step, in turn. An agent that is done is stepped with None."""

    def reset(self, seed=None, options=None):
        self._observations = self._reset(seed)
        self.rewards = dict.fromkeys(self.agents, 0.0)
        self._cumulative_rewards = dict.fromkeys(self.agents, 0.0)
        self.terminations = dict.fromkeys(self.agents, False)
        self.truncations = dict.fromkeys(self.agents, False)
        self.infos = {agent: {} for agent in self.agents}
        self.agent_selection = self.agents[0]

    def observe(self, agent):
        return self._observations[agent]

    def last(self, observe=True):
        agent = self.agent_selection
        return (self.observe(agent) if observe else None, self._cumulative_rewards[agent],
                self.terminations[agent], self.truncations[agent], self.infos[agent])

    def agent_iter(self, max_iter=2**63):
        while self.agents and max_iter > 0:
            max_iter -= 1
            yield self.agent_selection

    def step(self, action):
        if not self.agents:
            raise ValueError("reset first")
        agent = self.agent_selection
        after = self.agents.index(agent) + 1
        order = self.agents[after:] + self.agents[:after]
        if self.terminations[agent] or self.truncations[agent]:
            if action is not None:
                raise ValueError("an agent that is done takes only None")
            self.agents.remove(agent)
            order.remove(agent)
            for field in (self.rewards, self._cumulative_rewards, self.terminations,
                          self.truncations, self.infos):
                del field[agent]
        else:
            results = self._step({agent: action})
            self._cumulative_rewards[agent] = 0.0
            self.rewards = dict.fromkeys(self.agents, 0.0)
            for name, result in results.items():
                self._observations[name] = result["observation"]
                self.rewards[name] = result["reward"]
                self._cumulative_rewards[name] += result["reward"]
                self.terminations[name] = result["terminated"]
                self.truncations[name] = result["truncated"]
                self.infos[name] = result["info"]
        self.agent_selection = order[0] if order else None
