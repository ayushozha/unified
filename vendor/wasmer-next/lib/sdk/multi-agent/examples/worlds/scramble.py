"""Competitive: agents claim units of a stock too small for all. First come, first served.

The action is how many units to claim. Rewards sum to zero: units won minus the average.
Who wins depends on the order in which claims arrive, which the coordinator fixes.
"""

from unified_agents import run

ROUNDS = 5


class Agent:
    def reset(self, net, seed):
        self.net = net
        self.seen = []

    def act(self, step, action):
        # Rivals announce their claims to each other as well.
        self.seen.append([[sender, message["claim"]] for sender, message in self.net.receive()])
        for peer in self.net.peers:
            self.net.send(peer, {"claim": action})
        return None

    def state(self):
        return self.seen


class Referee:
    def reset(self, net, seed, agents):
        self.net, self.agents, self.ledger = net, agents, []
        return {agent: len(agents) for agent in agents}

    def resolve(self, step, order, lost):
        stock = len(self.agents)
        won = {agent: 0 for agent in order if agent not in lost}
        for agent, message in self.net.receive():
            if agent in won:
                won[agent] = min(message["claim"], stock)
                stock -= won[agent]
                self.ledger.append([step, agent, won[agent]])
        average = sum(won.values()) / max(len(won), 1)
        return {
            agent: {
                "observation": units,
                "reward": units - average,
                "terminated": step == ROUNDS,
                "info": {"won": units},
            }
            for agent, units in won.items()
        }

    def state(self):
        return self.ledger


def main(role):
    run(role())
