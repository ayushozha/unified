"""Run one private real Uvicorn listener for integration tests or measurements."""

import socket
import threading
import time
from contextlib import contextmanager

import uvicorn
from wasmer_rl.fusion_server import HOST


@contextmanager
def listener(app):
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        address = sock.getsockname()
        config = uvicorn.Config(app, access_log=False, proxy_headers=False, log_level="error", ws="none")
        server = uvicorn.Server(config)
        thread = threading.Thread(target=server.run, kwargs={"sockets": [sock]}, daemon=True)
        thread.start()
        try:
            deadline = time.monotonic() + 10
            while not server.started:
                if not thread.is_alive() or time.monotonic() >= deadline:
                    raise RuntimeError("local server did not start")
                thread.join(0.01)
            yield f"http://{HOST}:{address[1]}"
        finally:
            server.should_exit = True
            thread.join(90)
            if thread.is_alive():
                raise RuntimeError("local server did not stop")
