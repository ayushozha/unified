"""Runs the functions of ``wasmer_sdk.net`` on the event loop of their sandbox."""

from __future__ import annotations

import asyncio
import concurrent.futures
import threading
from typing import Callable, Coroutine, Dict, Optional


class _Calls:
    """The calls of one function, run on the event loop its sandbox was created on.

    The native core starts and cancels calls from its own threads, and waits
    for neither.
    """

    def __init__(self) -> None:
        self._loop = asyncio.get_running_loop()
        self._lock = threading.Lock()
        self._calls: Dict[int, concurrent.futures.Future] = {}
        self._last = 0

    def start(self, answering: Coroutine, closed: Callable[[RuntimeError], None]) -> int:
        """Run ``answering`` on the loop. The number returned cancels it.

        ``closed`` is called instead when the loop has closed and the sandbox
        outlived it.
        """
        with self._lock:
            self._last += 1
            call = self._last
        try:
            future = asyncio.run_coroutine_threadsafe(answering, self._loop)
        except RuntimeError as error:
            answering.close()
            closed(error)
            return call
        with self._lock:
            self._calls[call] = future
        future.add_done_callback(lambda _: self._forget(call))
        return call

    def cancel(self, call: int) -> None:
        future = self._forget(call)
        if future is not None:
            future.cancel()

    def _forget(self, call: int) -> Optional[concurrent.futures.Future]:
        with self._lock:
            return self._calls.pop(call, None)
