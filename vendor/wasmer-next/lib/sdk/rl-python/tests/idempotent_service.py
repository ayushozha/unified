"""A loopback payment-like provider for the cassette tests and benchmark. No real account.

It counts every request and applies an effect once per Idempotency-Key, like Stripe.
Requests without a key always apply a new effect. Request bodies are JSON objects with
a "label" naming the workflow, so one provider can serve many measured workflows.
"""

import json
import os
import signal
import sys
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Event, Lock, Thread
from time import monotonic_ns
from urllib.parse import parse_qs, urlsplit


def _label(body):
    try:
        return str(json.loads(body)["label"])
    except (ValueError, KeyError, TypeError):
        return ""


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 5

    def log_message(self, *_):
        pass

    def _reply(self, data, code=200):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        label = parse_qs(urlsplit(self.path).query).get("label", [None])[0]
        self._reply(json.dumps(self.server.stats(label)).encode())

    def do_POST(self):
        state = self.server
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if urlsplit(self.path).path == "/arm":
            plan = json.loads(body)
            hold = Event() if plan.get("hold") else None
            with state.lock:
                state.armed[plan["label"]] = (int(plan["index"]), plan["phase"], int(plan["pid"]), hold)
            return self._reply(b"{}")
        if urlsplit(self.path).path == "/fire":
            with state.lock:
                state.holding.pop(json.loads(body)["label"]).set()
            return self._reply(b"{}")
        key = self.headers.get("Idempotency-Key")
        sender = int(self.headers.get("X-Worker-Pid", "0"))
        label = _label(body)
        with state.lock:
            state.requests.append((monotonic_ns(), key, body, label))
            index = sum(1 for request in state.requests if request[3] == label)
            hook = state.hook
        if hook is not None:
            hook(index, "before")
        state.trigger(label, index, "before", sender)
        with state.lock:
            stored = state.replies.get(key) if key else None
            if stored is None:
                state.effects.append(label)
                stored = json.dumps(
                    {"effect": state.effects.count(label), "echo": body.decode("utf-8", "replace")}
                ).encode()
                if key:
                    state.replies[key] = stored
        if hook is not None:
            hook(index, "after")
        state.trigger(label, index, "after", sender)
        self._reply(stored)


class Provider(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.lock = Lock()
        self.requests = []
        self.replies = {}
        self.effects = []
        self.armed = {}
        self.holding = {}
        self.kills = {}
        self.hook = None

    def trigger(self, label, index, phase, sender=0):
        """SIGKILL an armed worker while it waits for the given request of a workflow.

        A request naming its sending process kills that process instead of the armed one.
        A held plan waits for /fire, so the benchmark can prepare a standby first.
        """
        with self.lock:
            plan = self.armed.get(label)
            if plan is None or plan[:2] != (index, phase):
                return
            del self.armed[label]
            if plan[3] is not None:
                self.holding[label] = plan[3]
        if plan[3] is not None:
            plan[3].wait(600)
        with self.lock:
            self.kills[label] = monotonic_ns()
        os.kill(sender or plan[2], signal.SIGKILL)

    def handle_error(self, request, client_address):
        # A deliberately killed client closes its socket while the reply is written.
        if not isinstance(sys.exc_info()[1], (BrokenPipeError, ConnectionResetError)):
            super().handle_error(request, client_address)

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/charge"

    def stats(self, label=None):
        """Requests and effects beyond one per distinct body, optionally for one workflow."""
        with self.lock:
            requests = [r for r in self.requests if label is None or r[3] == label]
            effects = sum(1 for e in self.effects if label is None or e == label)
            distinct = len({body for _, _, body, _ in requests})
            return {
                "requests": len(requests),
                "effects": effects,
                "duplicate_requests": len(requests) - distinct,
                "duplicate_effects": effects - distinct,
                "arrivals_ns": [at for at, _, _, _ in requests],
                "keyed": sum(1 for r in requests if r[1]),
                "kill_ns": self.kills.get(label),
                "held": label in self.holding,
            }


@contextmanager
def provider():
    server = Provider()
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


if __name__ == "__main__":
    # Separate process mode for the benchmark: print the URL, then serve until stdin closes.
    with provider() as peer:
        print(peer.url, flush=True)
        sys.stdin.read()
