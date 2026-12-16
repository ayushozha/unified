"""Verify the CLI's single-port host egress policy against a disposable loopback server."""

import json
import os
import socket
import ssl
import subprocess
import threading
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from tls_fixture import identity
from wasix_image import installer
from wheels import assets, verify

# Wasmer's native network maps this guest address to the host loopback.
GATEWAY = "10.0.2.2"
LOCAL = "127.0.0.1"


class Echo(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 10

    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "-1"))
        if self.path != "/echo" or not 0 <= length <= 1 << 16:
            self.send_error(400)
            return
        data = self.rfile.read(length)
        if not self.server.bodies and self.server.on_first:
            self.server.on_first()
        self.server.bodies.append(data)
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextmanager
def endpoints():
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    files = identity(GATEWAY)
    with TemporaryDirectory() as root:
        for name, data in files.items():
            (Path(root) / name).write_text(data)
        context.load_cert_chain(Path(root) / "cert.pem", Path(root) / "key.pem")
    with ThreadingHTTPServer((LOCAL, 0), Echo) as server, socket.socket() as denied:
        server.socket = context.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
        server.bodies = []
        server.on_first = None
        denied.bind((LOCAL, 0))
        denied.listen()
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield (
                {
                    "host": GATEWAY,
                    "port": server.server_port,
                    "denied": denied.getsockname()[1],
                    "ca": files["cert.pem"],
                },
                server,
            )
            denied.setblocking(False)
            try:
                connection, _ = denied.accept()
            except BlockingIOError:
                pass
            else:
                connection.close()
                raise AssertionError("the excluded port received a connection")
        finally:
            server.shutdown()
            thread.join()


def prepare(root, cache, fixtures):
    files = assets("clients")
    [name] = [f for f in files if f.endswith(".webc")]
    runtime = files.pop(name)
    program = root / name
    program.write_bytes(verify(name, runtime, (cache / name).read_bytes()))
    for key, spec in runtime["dependencies"].items():
        package, version = key.split("@")
        entry = root / "registry" / package / (version + ".webc")
        entry.parent.mkdir(parents=True, exist_ok=True)
        entry.write_bytes(verify(key, spec, (fixtures / spec["fixture"]).read_bytes()))
    return program, files


def exercise(client, bodies, *, sample=None):
    """Compare original bytes, what the host received and what the client read."""
    cli = Path(os.environ["WASMER_RL_CLI"]).resolve(strict=True)
    cache = Path(os.environ["WASMER_RL_WHEELS"])
    fixtures = Path(os.environ["WASMER_TEST_FILES"])
    with TemporaryDirectory() as directory, endpoints() as (settings, server):
        root = Path(directory)
        program, files = prepare(root, cache, fixtures)
        site = "/tmp/site-packages"
        paths = {name: record["size"] for name, record in files.items()}
        payload = bytearray()
        for name, spec in files.items():
            payload.extend(verify(name, spec, (cache / name).read_bytes()))
        settings.update(client=client, data=[body.hex() for body in bodies])
        payload.extend(json.dumps(settings).encode())
        source = (
            installer(paths, site)
            + "\nsys.path.insert(0,site)\n"
            + Path(__file__).with_name("guest_egress.py").read_text()
        )
        # The SDK applies policy to the translated loopback destination.
        cmd = [
            cli,
            "run",
            "--offline",
            "--no-tty",
            "--use",
            root / "registry",
            "--net-allow",
            f"tcp://{LOCAL}:{settings['port']}",
            program,
            "--",
            "-I",
            "-B",
            "-c",
            source,
        ]
        env = {
            "HOME": directory,
            "PATH": os.defpath,
            "WASMER_DIR": str(root / ".wasmer"),
            "RAYON_NUM_THREADS": "4",
        }
        with subprocess.Popen(
            cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, cwd=root
        ) as proc:
            try:
                if sample:
                    sample(proc.pid)
                    server.on_first = lambda: sample(proc.pid)
                out, err = proc.communicate(payload, timeout=180)
            finally:
                if proc.poll() is None:
                    proc.kill()
            if proc.returncode:
                raise RuntimeError(err[-1800:].decode(errors="replace"))
        times, actual = json.loads(out)
        if (
            not bodies
            or server.bodies != bodies
            or settings["data"] != actual
            or len(times) != len(bodies)
            or min(times) <= 0
        ):
            raise ValueError("unexpected transfer or timing")
        return times, actual
