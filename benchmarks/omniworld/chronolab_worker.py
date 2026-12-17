"""Local trainer client. Give a policy only its own command and public reply."""

import json
import math
import os
import selectors
import subprocess
from pathlib import Path
from time import monotonic

from chronolab_sources import sources

MAX_LINE = 32 * 1024
DEFAULT_SECONDS = 90


class WorkerFault(RuntimeError):
    """The worker must be replaced. Never score this as an invalid action."""


def _wait(file, event, until):
    with selectors.DefaultSelector() as selected:
        selected.register(file, event)
        remaining = until - monotonic()
        if remaining <= 0 or not selected.select(remaining):
            raise TimeoutError("incident worker deadline")


class IncidentWorker:
    def __init__(self, executable=None, *, timeout=DEFAULT_SECONDS):
        if isinstance(timeout, bool) or not math.isfinite(timeout) or timeout <= 0:
            raise ValueError("timeout must be positive")
        self.timeout = timeout
        command = Path(executable or os.environ["UNIFIED_INCIDENT_WORKER"]).resolve(strict=True)
        self.child = subprocess.Popen(
            [str(command), "--chronolab"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            bufsize=0,
            env={
                k: os.environ[k]
                for k in (
                    "UNIFIED_OMNI_FIXTURES",
                    "UNIFIED_OMNI_SCRATCH",
                    "UNIFIED_BYOC_LICENSE",
                    "RAYON_NUM_THREADS",
                    "TMPDIR",
                )
                if k in os.environ
            },
        )
        try:
            os.set_blocking(self.child.stdin.fileno(), False)
            os.set_blocking(self.child.stdout.fileno(), False)
            ready = self._receive(monotonic() + timeout)
            if (
                ready.get("ready") is not True
                or ready.get("max_line") != MAX_LINE
                or type(ready.get("slots")) is not int
                or ready["slots"] < 1
            ):
                raise WorkerFault("wrong worker protocol")
            self.slots = ready["slots"]
        except BaseException as exc:
            self._stop()
            if isinstance(exc, (OSError, ValueError, RecursionError)):
                raise WorkerFault("worker failed during startup") from exc
            raise

    def _receive(self, until):
        data = bytearray()
        while not data.endswith(b"\n"):
            _wait(self.child.stdout, selectors.EVENT_READ, until)
            fragment = os.read(self.child.stdout.fileno(), MAX_LINE - len(data) + 1)
            if not fragment or len(data) + len(fragment) > MAX_LINE:
                raise WorkerFault("missing or oversized reply")
            data.extend(fragment)
        reply = json.loads(data)
        if type(reply) is not dict:
            raise WorkerFault("invalid worker reply")
        return reply

    def _command(self, name, arg=None):
        request = (
            json.dumps([name, arg], ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
            + b"\n"
        )
        if len(request) > MAX_LINE:
            raise ValueError("request exceeds line limit")
        until = monotonic() + self.timeout
        try:
            if self.child.poll() is not None:
                raise WorkerFault("worker exited")
            pending = memoryview(request)
            while pending:
                _wait(self.child.stdin, selectors.EVENT_WRITE, until)
                pending = pending[os.write(self.child.stdin.fileno(), pending) :]
            reply = self._receive(until)
            if set(reply) not in ({"result"}, {"error"}):
                raise WorkerFault("unexpected worker reply")
        except (OSError, WorkerFault, ValueError, RecursionError) as exc:
            self._stop()
            raise WorkerFault(f"worker failed during {name}") from exc
        if "error" in reply:
            raise ValueError(reply["error"])
        return reply["result"]

    def open(self, case):
        return self._command("open", {"settings": case.settings(), "files": sources(case)})

    def turn(self, command):
        return self._command("turn", command)

    def save(self, slot):
        self._command("save", slot)

    def restore(self, slot):
        self._command("restore", slot)

    def release(self, slot):
        self._command("drop", slot)

    def grade(self):
        return self._command("grade")

    def stats(self):
        return self._command("stats")

    def _stop(self):
        if self.child.poll() is None:
            self.child.kill()
        self.child.wait()
        self.child.stdin.close()
        self.child.stdout.close()

    def close(self):
        self.child.stdin.close()
        try:
            self.child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self._stop()
        self.child.stdout.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
