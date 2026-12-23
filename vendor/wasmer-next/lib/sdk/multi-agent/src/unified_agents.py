"""Guest side of a multi-agent world. The host drives it over stdio; peers use sockets.

Define a class and pass an instance to `run`. An agent has
    reset(net, seed)              start an episode
    act(step, action) -> info     do the action; may call net.receive and net.send
and the referee has
    reset(net, seed, agents) -> {agent: observation}
    resolve(step, order, lost) -> {agent: {"observation", "reward", "terminated", ...}}
Either may have `state()`, whose JSON is hashed into the episode's digest.
"""

import hashlib
import json
import re
import socket
import sys

MAX_DATAGRAM = 65507
# Deep nesting exhausts the guest's stack inside `json`, which ends the process.
MAX_NESTING = 100
_STRING = re.compile(rb'"(?:[^"\\]|\\.)*"', re.DOTALL)


def _parse(data):
    if data.count(b"[") + data.count(b"{") > MAX_NESTING:
        depth = 0
        for byte in _STRING.sub(b"", data):
            depth += (byte in b"[{") - (byte in b"]}")
            if depth > MAX_NESTING:
                raise ValueError("a message is nested too deeply")
    return json.loads(data)


class Net:
    """This world's socket. Messages are JSON; the sender is known by its address."""

    def __init__(self, listen, peers):
        self.peers = {name: tuple(address) for name, address in peers.items()}
        self._names = {address: name for name, address in self.peers.items()}
        self._pending = []
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.bind(tuple(listen))

    def send(self, peer, message):
        """Queue `message` for `peer`. It leaves when this world has its turn."""
        data = json.dumps(message, separators=(",", ":")).encode()
        if len(data) > MAX_DATAGRAM:
            raise ValueError(f"a message is at most {MAX_DATAGRAM} bytes")
        self._pending.append((data, self.peers[peer]))

    def receive(self, count=None):
        """[(sender, message)] in arrival order: all that is here, or wait for `count`.

        What is not JSON, or is nested too deeply, is dropped.
        """
        self.socket.setblocking(count is not None)
        messages = []
        while count is None or len(messages) < count:
            try:
                data, address = self.socket.recvfrom(MAX_DATAGRAM)
            except BlockingIOError:
                break
            if address not in self._names:
                continue
            try:
                messages.append((self._names[address], _parse(data)))
            except ValueError:
                pass  # A rival must not be able to stop this world with a malformed message.
        return messages

    def flush(self):
        """Send what is queued. The host calls this through `run`."""
        self.socket.setblocking(True)
        pending, self._pending = self._pending, []
        for data, address in pending:
            self.socket.sendto(data, address)
        return len(pending)


def _digest(world):
    state = getattr(world, "state", None)
    if state is None:
        return None
    text = json.dumps(state(), sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(text.encode()).hexdigest()


def run(world):
    requests, replies = sys.stdin, sys.stdout
    # What the world prints must not be read as a reply.
    sys.stdout = sys.stderr
    net = None
    for line in requests:
        request = json.loads(line)
        op = request["op"]
        reply = {}
        if op == "reset":
            if net is None:
                net = Net(request["listen"], request["peers"])
            net.receive()
            net._pending.clear()
            if "agents" in request:
                reply["observations"] = world.reset(net, request["seed"], request["agents"])
            else:
                world.reset(net, request["seed"])
            reply["digest"] = _digest(world)
        elif op == "act":
            reply["info"] = world.act(request["step"], request["action"])
        elif op == "send":
            reply["sent"] = net.flush()
            reply["digest"] = _digest(world)
        elif op == "resolve":
            reply["results"] = world.resolve(request["step"], request["order"], request["lost"])
            reply["sent"] = net.flush()
            reply["digest"] = _digest(world)
        replies.write(json.dumps(reply, separators=(",", ":")) + "\n")
        replies.flush()
