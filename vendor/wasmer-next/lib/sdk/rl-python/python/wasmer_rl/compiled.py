"""Opt-in Monty interface with a checked Wasm tier and ordinary WASIX fallback."""

import json
from contextlib import ExitStack, contextmanager
from functools import lru_cache
from threading import get_ident
from time import monotonic

from . import _compact
from . import monty as sdk
from ._native import RpcCancellation
from ._numeric import MAX_EXCHANGES, TooManyCalls, Unsupported, integer, lower
from ._records import Fold, compile_records

MAX_PLANS = 64
DEFAULT_EXCHANGES = 63
TRACE_LIMIT = (DEFAULT_EXCHANGES + 1) * sdk.MAX_MESSAGE
MAX_GLOBALS = 256
# Empty error and print fields still occupy space on the WASIX wire.
RESULT_OVERHEAD = len(sdk._encode([None, None, []])) - len(b"null")


def _compile(code):
    return lower(code, compile_records)


def _plain_request(code):
    # Cache only immutable, validated wire bytes. Never retain caller
    # mappings, grants, printers or replies.
    return sdk._request(code, None, None, None, "main.py")[0]


class Monty:
    """Share compiled code between sessions, never inputs, replies or mutable worlds."""

    def __init__(self, *, package=None, request_timeout=30.0, exchanges=DEFAULT_EXCHANGES, compact=None):
        if type(exchanges) is not int or not 1 <= exchanges <= MAX_EXCHANGES:
            raise ValueError("invalid exchange limit")
        self._exchanges = exchanges
        self._timeout = sdk._check_timeout(request_timeout)
        self._package = sdk._verified_package(package) if package is not None else None
        self._compact = _compact.interpreter(compact) if compact is not None else None
        self._prepare = lru_cache(maxsize=MAX_PLANS)(_compact.prepare) if compact is not None else None
        self._plain = lru_cache(maxsize=MAX_PLANS)(_plain_request)
        self._compile = lru_cache(maxsize=MAX_PLANS)(_compile)
        self._sessions = None

    def __enter__(self):
        if self._sessions is not None:
            raise RuntimeError("pool already entered")
        self._sessions = sdk._Sessions(self._package)
        return self

    def __exit__(self, *args):
        self._sessions = None
        self._compile.cache_clear()
        self._plain.cache_clear()
        if self._prepare is not None:
            self._prepare.cache_clear()

    @contextmanager
    def checkout(self, *, script_name="main.py", cancel=None):
        sessions = self._sessions
        if sessions is None:
            raise RuntimeError("pool is closed")
        if not isinstance(script_name, str) or not script_name or "\0" in script_name:
            raise ValueError("invalid script name")
        if cancel is not None and not isinstance(cancel, RpcCancellation):
            raise TypeError("expected RpcCancellation")
        session = Session(self, script_name, cancel, sessions)
        try:
            yield session
        finally:
            session._close()


class Session:
    def __init__(self, pool, filename, cancel, sessions):
        self._pool = pool
        self._sessions = sessions
        self._filename = filename
        self._cancel = cancel
        self._owner = get_ident()
        self._deadline = monotonic() + pool._timeout
        self._busy = self._closed = False
        self._stack = None
        self._guest = self._channel = None
        self._compact_used = False
        self._scope = {}
        self._has_text = False
        self._remaining = pool._exchanges
        self._bytes = TRACE_LIMIT
        self._history = []
        self.tape = None

    @property
    def backend(self):
        if self._compact_used:
            return "compact"
        return "wasix" if self._guest is not None else "wasm"

    def _check(self):
        if self._cancel is not None and self._cancel.cancelled:
            raise RuntimeError("cancelled")
        if monotonic() >= self._deadline:
            raise TimeoutError("guest session expired")

    def _close(self):
        self._closed = True
        self._sessions = None
        if self._stack is not None:
            self._stack.close()
        # The numeric transcript and the WASIX binary tape are different
        # formats. Never present the former as a replayable WASIX recording.
        self.tape = (tuple(self._history), self._guest.tape if self._guest else None)
        self._channel = None
        self._history.clear()
        self._scope.clear()

    def _python(self, code, inputs, bindings, printer):
        # Only JSON globals cross the boundary, in one message. Do not
        # re-run earlier source or prior callbacks to rebuild the session.
        merged = {**self._scope, **inputs}
        sdk._request(code, merged, bindings, printer, self._filename)
        with ExitStack() as stack:
            self._guest = stack.enter_context(
                self._sessions.checkout(
                    self._filename, self._cancel, min(self._remaining, DEFAULT_EXCHANGES) + 1, self._deadline
                )
            )
            self._stack = stack.pop_all()
        self._scope.clear()
        self._check()
        return self._guest.feed_run(code, inputs=merged, external_lookup=bindings, print_callback=printer)

    def _ensure_credit(self, need=1):
        if self._remaining < need:
            self._closed = True
            raise sdk.MontyRuntimeError("call limit")

    def _record(self, kind, *blobs):
        self._bytes -= sum(map(len, blobs))
        if self._bytes < 0:
            self._closed = True
            raise sdk.MontyRuntimeError("recording limit")
        self._history.append((kind, *blobs))

    def _external(self, plan, values, bindings):
        self._ensure_credit()
        self._check()
        self._remaining -= 1
        pos = len(values) - len(plan.keywords)
        kwargs = dict(zip(plan.keywords, values[pos:], strict=True)) if plan.keywords else {}
        args = values[:pos]
        call = sdk._encode([plan.tool, args, kwargs])
        if self._bytes < len(call):
            self._closed = True
            raise sdk.MontyRuntimeError("recording limit")
        # Arguments are bounded integers copied out of Wasm. No conversion
        # from untrusted Python containers or references is needed here.
        try:
            result = bindings[plan.tool](*args, **kwargs)
            reply = sdk._encode(result)
        except Exception:  # noqa: BLE001 - suppress private host failures
            reply = b""
        self._record("lookup", call, reply)
        self._check()
        if not reply:
            raise sdk.MontyRuntimeError("RuntimeError: external call failed")
        return reply

    def feed_run(self, code, *, inputs=None, external_lookup=None, print_callback=None):
        if self._closed or self._busy or get_ident() != self._owner:
            raise RuntimeError("session closed, busy or owned by another thread")
        self._check()
        self._busy = True
        try:
            if self._guest is not None:
                return self._guest.feed_run(
                    code, inputs=inputs, external_lookup=external_lookup, print_callback=print_callback
                )
            if (
                inputs is None
                and external_lookup is None
                and type(code) is str
                and type(self._filename) is str
                and self._filename == "main.py"
                and (print_callback is None or callable(print_callback))
            ):
                request = self._pool._plain(code)
                inputs, bindings = {}, {}
            else:
                request, inputs, bindings = sdk._request(
                    code, inputs, external_lookup, print_callback, self._filename
                )
            self._ensure_credit()
            if self._channel is not None:
                return _compact.feed(self, code, inputs, bindings, print_callback)
            scope = self._scope | inputs
            try:
                if type(code) is not str or any(
                    k.startswith("__") or not integer(v) for k, v in inputs.items()
                ):
                    raise Unsupported
                compiled = self._pool._compile(code)
                fold = compiled if isinstance(compiled, Fold) else None
                plan = fold.calls if fold else compiled
                extra = 3 if fold else 0
                if plan is None or len(scope) + len(plan.writes) + extra > MAX_GLOBALS:
                    raise Unsupported
                if self._has_text and plan.tool:
                    # A tool reply could expand the state after an effect.
                    # Let the ordinary guest own that feed from the start.
                    raise Unsupported
                updates, values = plan.run(scope, bindings)
                if plan.array or self._has_text:
                    # Include prior globals and later scalar writes. A future
                    # larger request must still fit the single-message limit.
                    try:
                        sdk._request(code, scope | updates, bindings, print_callback, self._filename)
                    except sdk.MessageLimitError as exc:
                        raise Unsupported from exc
            except TooManyCalls:
                self._closed = True
                raise sdk.MontyRuntimeError("call limit") from None
            except Unsupported:
                if self._pool._compact is not None and not bindings and self._filename == "main.py":
                    return _compact.feed(self, code, scope, bindings, print_callback)
                return self._python(code, inputs, bindings, print_callback)

            self._check()
            self._remaining -= 1
            self._record("feed", request)
            scope.update(updates)
            self._scope = scope
            if plan.text or self._has_text:
                self._has_text = any(type(value) is str for value in scope.values())
            if plan.row:
                self._ensure_credit(len(values) // plan.row.size)
                if fold:
                    self._scope[fold.total] = fold.seed
                for row in plan.row.iter_unpack(values):
                    self._scope[plan.writes[0]] = row[0]
                    reply = self._external(plan, row[1:], bindings)
                    if fold:
                        try:
                            fold.consume(self._scope, reply)
                        except (Unsupported, RuntimeError, ValueError, OverflowError, RecursionError):
                            # Host effects already happened. Never restart this feed.
                            self._closed = True
                            raise sdk.MontyRuntimeError("unsupported record or arithmetic trap") from None
                        self._check()
                return self._scope[fold.total] if fold else None
            if plan.tool:
                reply = self._external(plan, values, bindings)
                value = json.loads(reply)
                if plan.target is not None:
                    # A returned JSON container must not alias session storage.
                    self._scope[plan.target] = json.loads(reply) if isinstance(value, (dict, list)) else value
                if plan.returns and len(reply) + RESULT_OVERHEAD > sdk.MAX_MESSAGE:
                    raise sdk.MontyRuntimeError("ValueError: message limit")
                return value if plan.returns else None
            return values[0] if plan.returns else None
        finally:
            self._busy = False
