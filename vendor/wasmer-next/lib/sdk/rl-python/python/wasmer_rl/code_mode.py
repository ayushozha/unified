"""FastMCP CodeMode provider. All submitted Python is interpreted in a WASIX guest."""

import asyncio
import inspect
import keyword
from contextlib import suppress
from pathlib import Path
from time import monotonic

from ._native import RpcCancellation
from .monty import Monty, _check_timeout

_GUEST = Path(__file__).with_name("_code_mode_guest.py").read_text(encoding="utf-8")


class _Invocation:
    """One guest and at most one pending tool. Never reuse state across clients."""

    def __init__(self, functions, timeout):
        self.loop = asyncio.get_running_loop()
        self.stop = RpcCancellation()
        self.functions = functions
        self.end = monotonic() + timeout
        self.pending = None

    def cancel(self):
        self.stop.cancel()
        if (pending := self.pending) is not None:
            pending.cancel()

    async def _call(self, fn, args, kwargs):
        if self.stop.cancelled:
            raise asyncio.CancelledError
        if inspect.iscoroutinefunction(fn):
            return await fn(*args, **kwargs)
        result = await asyncio.to_thread(fn, *args, **kwargs)
        return await result if inspect.isawaitable(result) else result

    def dispatch(self, name, args, kwargs):
        if not isinstance(name, str) or not isinstance(args, list) or not isinstance(kwargs, dict):
            raise TypeError("invalid tool request")
        if self.stop.cancelled or monotonic() >= self.end:
            raise TimeoutError("request expired")
        fn = self.functions[name]
        pending = asyncio.run_coroutine_threadsafe(self._call(fn, args, kwargs), self.loop)
        self.pending = pending
        try:
            if self.stop.cancelled:
                raise TimeoutError("request cancelled")
            return pending.result(timeout=max(0, self.end - monotonic()))
        finally:
            pending.cancel()
            self.pending = None

    def run(self, package, timeout, code, inputs):
        with (
            Monty(package=package, request_timeout=timeout) as pool,
            pool.checkout(cancel=self.stop) as session,
        ):
            return session.feed_run(
                _GUEST,
                inputs={"_request": [code, inputs, list(self.functions)]},
                external_lookup={"_dispatch": self.dispatch},
                print_callback=lambda *_: None,
            )


class WasmerSandboxProvider:
    """Supply as CodeMode(sandbox_provider=WasmerSandboxProvider())."""

    def __init__(self, *, package=None, timeout=30.0):
        self.package = package
        self.timeout = _check_timeout(timeout)

    async def run(self, code, *, inputs=None, external_functions=None):
        values = {} if inputs is None else inputs
        functions = {} if external_functions is None else external_functions
        if not isinstance(code, str):
            raise TypeError("code must be a string")
        for mapping in (values, functions):
            if not isinstance(mapping, dict) or any(
                not isinstance(name, str)
                or not name.isidentifier()
                or keyword.iskeyword(name)
                or name == "__builtins__"
                for name in mapping
            ):
                raise ValueError("expected valid Python names")
        if any(not callable(fn) for fn in functions.values()):
            raise TypeError("expected callable tools")
        task = _Invocation(functions.copy(), self.timeout)
        worker = asyncio.create_task(
            asyncio.to_thread(task.run, self.package, self.timeout, code, values.copy())
        )
        try:
            async with asyncio.timeout(self.timeout):
                return await asyncio.shield(worker)
        except (asyncio.CancelledError, TimeoutError):
            task.cancel()
            # Wait for native guest teardown, retaining the caller's cancellation.
            with suppress(Exception):
                await worker
            raise
