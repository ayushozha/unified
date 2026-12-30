"""Monty-style synchronous JSON sessions in offline WASIX Python."""

import hashlib
import json
import os
import sys
from contextlib import contextmanager
from functools import partial
from pathlib import Path
from queue import SimpleQueue
from threading import Event, Lock, Thread, get_ident
from time import monotonic

from ._native import _SessionHost

PACKAGE = "examples/python--python@3.13.5.webc"
DIGEST = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
MAX_MESSAGE = 65536
GUEST = Path(__file__).with_name("_monty_guest.py").read_text(encoding="utf-8")


class MontyRuntimeError(RuntimeError):
    """An exception in guest code or a failed session."""


class MontySyntaxError(SyntaxError):
    """The guest rejected the Python source."""


class MessageLimitError(ValueError):
    """A request exceeds the bounded command channel."""


def _encode(value):
    raw = json.dumps(value, allow_nan=False, separators=(",", ":")).encode()
    if len(raw) > MAX_MESSAGE:
        raise MessageLimitError("message limit")
    return raw


def _decode(data):
    value = json.loads(data)
    # Reject NaN, infinity and overflowed floating point literals in guest data.
    _encode(value)
    return value


def _lookup(data, bindings):
    try:
        name, args, kwargs = _decode(data)
        target = bindings[name]
        if args is None and kwargs is None and not callable(target):
            return _encode(target)
        if isinstance(args, list) and isinstance(kwargs, dict) and callable(target):
            return _encode(target(*args, **kwargs))
    except Exception:  # noqa: BLE001 - never expose host exception text to a guest
        return b""
    return b""


def _check_timeout(seconds):
    if type(seconds) not in (int, float) or not 0.001 <= seconds <= 3600:
        raise ValueError("invalid session deadline")
    return seconds


def _request(code, inputs, external_lookup, print_callback, filename, *, cell=False):
    if not isinstance(code, str) or (print_callback is not None and not callable(print_callback)):
        raise TypeError("expected source text and an optional print callback")
    inputs = {} if inputs is None else inputs
    bindings = {} if external_lookup is None else external_lookup
    for mapping in (inputs, bindings):
        if not isinstance(mapping, dict) or any(
            not isinstance(k, str) or not k.isidentifier() for k in mapping
        ):
            raise ValueError("expected a dictionary of Python names")
    bindings = bindings.copy()
    flags = {name: callable(value) for name, value in bindings.items()}
    payload = [code, inputs, flags, filename]
    if cell:
        payload.append(True)
    request = _encode(payload)
    return request, inputs, bindings


def _verified_package(package):
    if package is None:
        package = (Path(os.environ["WASMER_TEST_FILES"]) / PACKAGE).read_bytes()
    if type(package) is not bytes or hashlib.sha256(package).hexdigest() != DIGEST:
        raise ValueError("unexpected Python package")
    return package


class Monty:
    """Each checkout owns a fresh sandbox with a single wall-clock deadline."""

    def __init__(self, *, package=None, request_timeout=30.0):
        self._package = _verified_package(package)
        self._timeout = _check_timeout(request_timeout)
        self._sessions = None

    def __enter__(self):
        if self._sessions is not None:
            raise RuntimeError("pool already entered")
        self._sessions = _Sessions(self._package)
        return self

    def __exit__(self, *args):
        self._sessions = None

    @contextmanager
    def checkout(self, *, script_name="main.py", cancel=None):
        sessions = self._sessions
        if sessions is None:
            raise RuntimeError("pool is closed")
        with sessions.checkout(script_name, cancel, 64, monotonic() + self._timeout) as session:
            yield session


class _Sessions:
    """One lazily loaded client per open pool. Only creation needs the lock."""

    def __init__(self, package):
        self._package = package
        self._host = None
        self._lock = Lock()

    @contextmanager
    def checkout(self, script_name, cancel, max_calls, deadline):
        if not isinstance(script_name, str) or not script_name or "\0" in script_name:
            raise ValueError("invalid script name")
        with self._lock:
            if self._host is None:
                if deadline - monotonic() < 0.001:
                    raise TimeoutError("guest session expired")
                # Avoid retaining the temporary WebC in this suspended generator.
                self._host = _SessionHost(
                    self._package if self._package is not None else _verified_package(None), MAX_MESSAGE
                )
        remaining = deadline - monotonic()
        if remaining < 0.001:
            raise TimeoutError("guest session expired")
        session = MontySession(script_name, remaining)
        worker = Thread(target=session._run, args=(self._host, cancel, max_calls))
        worker.start()
        try:
            if session._receive() != ("feed", b""):
                raise MontyRuntimeError("unexpected initial message")
            yield session
        finally:
            session._closing.set()
            session._replies.put(b"")
            worker.join()


class MontySession:
    """All host callbacks run on the thread that checked out this session."""

    def __init__(self, filename, timeout):
        self._thread = get_ident()
        self._filename = filename
        self._timeout = timeout
        self._events = SimpleQueue()
        self._replies = SimpleQueue()
        self._closing = Event()
        self._busy = False
        self.tape = None

    def _exchange(self, kind, data):
        if self._closing.is_set():
            return b""
        self._events.put((kind, data))
        return self._replies.get(timeout=self._timeout)

    def _run(self, host, cancel, max_calls):
        try:
            tools = {kind: partial(self._exchange, kind) for kind in ("feed", "lookup")}
            report = host.exec_rpc(
                GUEST, timeout_ms=int(self._timeout * 1000), tools=tools, max_calls=max_calls, cancel=cancel
            )
            self.tape = report["tape"]
            self._events.put(("end", report["reason"]))
        except BaseException as exc:  # noqa: BLE001 - re-raise worker failures on the caller
            self._events.put(("error", exc))

    def _receive(self):
        kind, data = self._events.get()
        if kind in ("end", "error"):
            self._closing.set()
            if kind == "error":
                raise data
            if data == "timeout":
                raise TimeoutError("guest session expired")
            raise MontyRuntimeError(data)
        return kind, data

    def feed_run(self, code, *, inputs=None, external_lookup=None, print_callback=None):
        return self._submit(code, inputs, external_lookup, print_callback, cell=False)

    def feed_cell(self, code):
        """Return guest-rendered text and output events for one notebook cell."""
        return self._submit(code, None, None, None, cell=True)

    def _submit(self, code, inputs, external_lookup, print_callback, *, cell):
        if self._closing.is_set() or self._busy or get_ident() != self._thread:
            raise RuntimeError("session closed, busy or owned by another thread")
        request, _, bindings = _request(
            code, inputs, external_lookup, print_callback, self._filename, cell=cell
        )
        self._busy = True
        try:
            self._replies.put(request)
            kind, data = self._receive()
            while kind == "lookup":
                self._replies.put(_lookup(data, bindings))
                kind, data = self._receive()
            return self._result(data, print_callback, cell=cell)
        finally:
            self._busy = False

    @staticmethod
    def _result(data, print_callback, *, cell=False):
        error, value, events = _decode(data)
        for stream, text in events:
            if stream not in ("stdout", "stderr") or not isinstance(text, str):
                raise MontyRuntimeError("invalid print event")
            if cell:
                continue
            if print_callback is None:
                (sys.stdout if stream == "stdout" else sys.stderr).write(text)
            else:
                print_callback(stream, text)
        if cell:
            if not all(part is None or isinstance(part, str) for part in (error, value)):
                raise MontyRuntimeError("invalid notebook response")
            return error, value, events
        if error in ("SyntaxError", "IndentationError", "TabError"):
            raise MontySyntaxError(value)
        if error is not None:
            raise MontyRuntimeError(f"{error}: {value}")
        return value
