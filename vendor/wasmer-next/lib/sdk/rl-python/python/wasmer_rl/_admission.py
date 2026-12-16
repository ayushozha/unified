"""Bound outstanding requests on one loopback worker event loop."""

import asyncio
from collections import OrderedDict

from starlette.concurrency import run_in_threadpool
from starlette.responses import JSONResponse

QUEUE_SECONDS = 10
REALTIME_BURST = 3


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
        self.available = concurrency
        self.max_queue = max_queue
        self.batch = OrderedDict()
        self.realtime = OrderedDict()
        self.burst = 0
        self.pressure = _memory_check(max_rss, min_available)
        self.monitor = monitor
        self.running = set()

    def _decline(self, reason):
        if self.monitor:
            self.monitor.rejections.labels(reason).inc()
        detail = "all workers are busy" if reason in ("full", "expired") else "memory unavailable"
        return JSONResponse({"detail": detail}, status_code=503)

    async def _wait(self, realtime):
        lane = self.realtime if realtime else self.batch
        ticket = asyncio.get_running_loop().create_future()
        lane[ticket] = None
        if self.monitor:
            self.monitor.waiting.inc()
        try:
            async with asyncio.timeout(QUEUE_SECONDS):
                await ticket
        except (asyncio.CancelledError, TimeoutError):
            # A grant can race cancellation before the waiting task resumes.
            if ticket.done() and not ticket.cancelled():
                self._release()
            raise
        finally:
            lane.pop(ticket, None)
            if self.monitor:
                self.monitor.waiting.dec()

    def _release(self):
        # Hand the slot to an existing waiter before accepting a new arrival.
        while self.realtime or self.batch:
            urgent = bool(self.realtime) and (not self.batch or self.burst < REALTIME_BURST)
            lane = self.realtime if urgent else self.batch
            ticket, _ = lane.popitem(last=False)
            if ticket.cancelled():
                continue
            self.burst = self.burst + 1 if urgent and self.batch else 0
            ticket.set_result(None)
            return
        self.burst = 0
        self.available += 1

    def _finished(self, task):
        self.running.remove(task)
        self._release()
        if not task.cancelled():
            task.exception()  # Retrieve an exception even if the caller disconnected.

    async def dispatch(self, request, receive_body, execute):
        if not self.available:
            if len(self.batch) + len(self.realtime) >= self.max_queue:
                return self._decline("full")
            if self.pressure and (reason := self.pressure()):
                return self._decline(reason)
            try:
                # ASGI state belongs to trusted server middleware, never to the payload.
                await self._wait(request.scope.get("state", {}).get("wasmer_realtime") is True)
            except TimeoutError:
                return self._decline("expired")
        else:
            self.available -= 1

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
                self._release()
