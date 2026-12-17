"""A loopback payment-like provider for the cassette tests and benchmark. No real account.

It counts every request and applies an effect once per Idempotency-Key, like Stripe.
Requests without a key always apply a new effect.
"""

import json
import sys
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Lock, Thread
from time import monotonic_ns


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 5

    def log_message(self, *_):
        pass

    def do_GET(self):
        body = json.dumps(self.server.stats()).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        state = self.server
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        key = self.headers.get("Idempotency-Key")
        with state.lock:
            state.requests.append((monotonic_ns(), key, body))
            hook = state.hook
            index = len(state.requests)
        if hook is not None:
            hook(index, "before")
        with state.lock:
            stored = state.replies.get(key) if key else None
            if stored is None:
                state.effects += 1
                stored = json.dumps(
                    {"effect": state.effects, "echo": body.decode("utf-8", "replace")}
                ).encode()
                if key:
                    state.replies[key] = stored
        if hook is not None:
            hook(index, "after")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(stored)))
        self.end_headers()
        self.wfile.write(stored)


class Provider(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.lock = Lock()
        self.requests = []
        self.replies = {}
        self.effects = 0
        self.hook = None

    def handle_error(self, request, client_address):
        # A deliberately killed client closes its socket while the reply is written.
        if not isinstance(sys.exc_info()[1], (BrokenPipeError, ConnectionResetError)):
            super().handle_error(request, client_address)

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/charge"

    def stats(self):
        """Requests beyond one per distinct body, and effects beyond one per distinct body."""
        with self.lock:
            distinct = len({body for _, _, body in self.requests})
            return {
                "requests": len(self.requests),
                "effects": self.effects,
                "duplicate_requests": len(self.requests) - distinct,
                "duplicate_effects": self.effects - distinct,
                "arrivals_ns": [at for at, _, _ in self.requests],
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
