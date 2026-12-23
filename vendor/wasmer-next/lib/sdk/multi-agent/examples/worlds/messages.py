"""The benchmark's workload. Both arms run it unchanged, so it reads its socket directly:
senders on the host's loopback arrive from addresses that name no peer."""

import json
import time

from unified_agents import run


def receive(net):
    return json.loads(net.socket.recv(2048))


class Agent:
    def reset(self, net, seed):
        self.net = net
        net.socket.setblocking(True)

    def act(self, step, action):
        if "laps" in action:
            return self.ring(action["next"], action["laps"], action["first"])
        # One message to the next agent and one to the referee; one from the previous agent.
        heard = receive(self.net) if action["heard"] else None
        self.net.send(action["next"], step)
        self.net.send("referee", step)
        return heard

    def ring(self, peer, laps, first):
        """Pass a token around all agents. The first agent times each lap."""
        sock, to = self.net.socket, self.net.peers[peer]
        if not first:
            for _ in range(laps):
                sock.sendto(sock.recv(64), to)
            return None
        times = []
        for lap in range(laps):
            token = b"%063d" % lap
            started = time.perf_counter_ns()
            sock.sendto(token, to)
            if sock.recv(64) != token:
                raise RuntimeError("a token was lost")
            times.append(time.perf_counter_ns() - started)
        return times


class Referee:
    def reset(self, net, seed, agents):
        self.net = net
        net.socket.setblocking(True)
        return {agent: None for agent in agents}

    def resolve(self, step, order, lost):
        messages = [receive(self.net) for _ in order] if self.messages else []
        return {agent: {"observation": sum(messages)} for agent in order}


def main(role, messages):
    # Whether steps bring the referee messages; the ring does not.
    role.messages = messages
    run(role())
