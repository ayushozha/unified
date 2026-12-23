"""Cooperative: every agent holds one secret number and all must learn the total.

Action 1 tells every peer what this agent knows; action 0 keeps quiet. The team shares one
reward: 1 when every agent reports the right total, else a small cost for the time taken.
"""

import random

from unified_agents import run


class Agent:
    def reset(self, net, seed):
        self.net = net
        self.known = {"me": random.Random(seed).randrange(100)}

    def act(self, step, action):
        heard = self.net.receive()
        for sender, message in heard:
            self.known[sender] = message["secret"]
        if action:
            for peer in self.net.peers:
                if peer != "referee":
                    self.net.send(peer, {"secret": self.known["me"]})
        self.net.send("referee", {"secret": self.known["me"], "total": sum(self.known.values())})
        return {"heard": [sender for sender, _ in heard]}

    def state(self):
        return self.known


class Referee:
    def reset(self, net, seed, agents):
        self.net, self.agents, self.history = net, agents, []
        return {agent: 0 for agent in agents}

    def resolve(self, step, order, lost):
        reports = dict(self.net.receive())
        self.history.append([[agent, report["total"]] for agent, report in reports.items()])
        total = sum(report["secret"] for report in reports.values())
        done = not lost and all(reports[a]["total"] == total for a in self.agents)
        reward = 1.0 if done else -0.1
        return {
            agent: {"observation": step, "reward": reward, "terminated": done}
            for agent in reports
        }

    def state(self):
        return self.history


def main(role):
    run(role())
