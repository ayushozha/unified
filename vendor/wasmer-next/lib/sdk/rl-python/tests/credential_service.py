"""A local TLS peer for the credential tests and benchmark. No real account."""

import json
import secrets
import ssl
import sys
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "images"))
from tls_fixture import identity


class Handler(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def do_GET(self):
        state = self.server
        auth = self.headers.get("Authorization")
        key = self.headers.get("X-API-Key")
        valid = (auth == "Bearer " + state.token and key is None) or (key == state.token and auth is None)
        state.requests.append((self.path, "bearer" if auth else "api_key", valid))
        payload = {"public": state.value, "server_only": "sensitive field"}
        code = 200 if valid else 401
        if self.path == "/redirect":
            code = 302
        if self.path == "/error":
            code = 503
        if self.path == "/echo":
            payload["credential"] = state.token
        if self.path == "/large":
            payload["public"] = "x" * 65537
        body = json.dumps(payload).encode()
        if self.path == "/escaped":
            body = b'{"field":"' + b"".join(f"\\u{ord(char):04x}".encode() for char in state.token) + b'"}'
        if self.path == "/broken":
            body = b"{"
        self.send_response(code)
        self.send_header("Content-Type", "text/html" if self.path == "/html" else "application/json")
        self.send_header("Content-Length", str(len(body) + (5 if self.path == "/short" else 0)))
        self.send_header("X-Private", state.token)
        if self.path == "/redirect":
            self.send_header("Location", "/balance")
        self.end_headers()
        self.wfile.write(body)


@contextmanager
def service():
    tls = identity()
    with TemporaryDirectory() as temp:
        cert, key = (Path(temp) / name for name in ("cert.pem", "key.pem"))
        cert.write_text(tls["cert.pem"])
        key.write_text(tls["key.pem"])
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.socket = context.wrap_socket(server.socket, server_side=True)
        server.url = f"https://127.0.0.1:{server.server_port}"
        server.ca = tls["cert.pem"]
        server.requests = []
        server.token = secrets.token_urlsafe(24)
        server.value = 17
        worker = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05})
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()
