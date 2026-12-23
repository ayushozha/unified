"""Competitive and turn-based: players take 1 to 3 stones; whoever takes the last one wins.

Each move goes to the referee and to the rival, who keeps a count of its own.
"""

from unified_agents import run

STONES = 10


class Agent:
    def reset(self, net, seed):
        self.net, self.stones = net, STONES

    def act(self, step, action):
        for _, message in self.net.receive():
            self.stones -= message["take"]
        self.stones -= action
        for peer in self.net.peers:
            self.net.send(peer, {"take": action})
        return {"stones": self.stones}

    def state(self):
        return self.stones


class Referee:
    def reset(self, net, seed, agents):
        self.net, self.agents, self.stones = net, agents, STONES
        return {agent: STONES for agent in agents}

    def resolve(self, step, order, lost):
        for player, message in self.net.receive():
            legal = 1 <= message["take"] <= min(3, self.stones)
            self.stones -= message["take"] if legal else 0
            if not legal or self.stones == 0:
                return {
                    agent: {
                        "observation": self.stones,
                        "reward": 1.0 if (agent == player) == legal else -1.0,
                        "terminated": True,
                    }
                    for agent in self.agents
                }
        return {agent: {"observation": self.stones} for agent in self.agents if agent not in lost}

    def state(self):
        return self.stones


def main(role):
    run(role())
