"""Bound outstanding requests on one loopback worker event loop."""

import asyncio

from starlette.concurrency import run_in_threadpool
from starlette.responses import JSONResponse

QUEUE_SECONDS = 10


def _memory_check(max_rss, min_available):
    for value in (max_rss, min_available):
        if value is not None and (type(value) is not int or value <= 0):
            raise ValueError("memory limits must be positive integer byte counts")
    if max_rss is None and min_available is None:
        return None

    import psutil

    def pressure():
        try:
            if max_rss is not None and psutil.Process().memory_info().rss >= max_rss:
                return "rss"
            if min_available is not None and psutil.virtual_memory().available < min_available:
                return "available"
        except (psutil.Error, OSError):
            return "sample_error"
        return None

    return pressure


class Admission:
    def __init__(self, concurrency, max_queue, max_rss, min_available, monitor):
        if type(max_queue) is not int or max_queue < 0:
            raise ValueError("max_queue must be a nonnegative integer")
        self.slots = asyncio.BoundedSemaphore(concurrency)
        self.max_queue = max_queue
        self.waiting = 0
        self.pressure = _memory_check(max_rss, min_available)
        self.monitor = monitor
        self.running = set()

    def _decline(self, reason):
        if self.monitor:
            self.monitor.rejections.labels(reason).inc()
        detail = "all workers are busy" if reason in ("full", "expired") else "memory unavailable"
        return JSONResponse({"detail": detail}, status_code=503)

    async def _wait(self):
        # All queue accounting runs on the application event loop.
        self.waiting += 1
        if self.monitor:
            self.monitor.waiting.inc()
        try:
            async with asyncio.timeout(QUEUE_SECONDS):
                await self.slots.acquire()
        finally:
            self.waiting -= 1
            if self.monitor:
                self.monitor.waiting.dec()

    def _finished(self, task):
        self.running.remove(task)
        self.slots.release()
        if not task.cancelled():
            task.exception()  # Retrieve an exception even if the caller disconnected.

    async def dispatch(self, request, receive_body, execute):
        if self.slots.locked():
            if self.waiting >= self.max_queue:
                return self._decline("full")
            if self.pressure and (reason := self.pressure()):
                return self._decline(reason)
            try:
                await self._wait()
            except TimeoutError:
                return self._decline("expired")
        else:
            await self.slots.acquire()

        task = None
        try:
            if self.pressure and (reason := self.pressure()):
                return self._decline(reason)
            body = await receive_body(request)
            if isinstance(body, JSONResponse):
                return body
            if self.pressure and (reason := self.pressure()):
                return self._decline(reason)
            # A cancelled HTTP coroutine cannot stop code already running on a thread.
            task = asyncio.create_task(run_in_threadpool(execute, body))
            self.running.add(task)
            task.add_done_callback(self._finished)
            return await asyncio.shield(task)
        finally:
            if task is None:
                self.slots.release()
