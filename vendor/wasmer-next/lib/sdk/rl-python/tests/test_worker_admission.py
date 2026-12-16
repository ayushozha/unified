"""Check that a burst cannot consume unauthorized slots or uploads."""

import asyncio
from importlib import import_module
from threading import Event
from types import SimpleNamespace

import pytest

pytest.importorskip("starlette")
pytest.importorskip("uvicorn")
fusion = pytest.importorskip("sandbox_fusion")
server = import_module("wasmer_rl.fusion_server")
gate = import_module("wasmer_rl._admission")
Request = import_module("starlette.requests").Request
BODY = b'{"language":"python","code":"pass"}'


def route(runner=None, **options):
    return server.create_app(runner, **options).routes[0].endpoint


def request(body=BODY, receive=None):
    async def read():
        if body is None:
            pytest.fail("a rejected request consumed its body")
        return {"type": "http.request", "body": body}

    return Request({"type": "http", "headers": [(b"content-type", b"application/json")]}, receive or read)


class Worker:
    def __init__(self):
        self.calls = 0
        self.entered = Event()
        self.release = Event()

    def run(self, req):
        self.calls += 1
        self.entered.set()
        if not self.release.wait(5):
            raise RuntimeError("worker was not released")
        return fusion.RunCodeResponse(status="Failed", message="test")


@pytest.mark.parametrize("key", ["max_queue", "max_rss_bytes", "min_available_bytes"])
@pytest.mark.parametrize("invalid", [False, -1, 1.0, "1"])
def test_invalid_limits(key, invalid):
    with pytest.raises(ValueError):
        route(**{key: invalid})


@pytest.mark.parametrize("key", ["max_rss_bytes", "min_available_bytes"])
def test_zero_memory_limit(key):
    with pytest.raises(ValueError):
        route(**{key: 0})


def test_cancelling_request_does_not_cancel_worker():
    async def run():
        worker = Worker()
        call = route(worker, max_queue=1)
        current = asyncio.create_task(call(request()))
        try:
            assert await asyncio.to_thread(worker.entered.wait, 3)
            current.cancel()
            with pytest.raises(asyncio.CancelledError):
                await current
            queued = asyncio.create_task(call(request(None)))
            await asyncio.sleep(0)
            assert not queued.done()
            assert (await call(request(None))).status_code == 503
            queued.cancel()
            with pytest.raises(asyncio.CancelledError):
                await queued
            admitted = asyncio.create_task(call(request()))
            await asyncio.sleep(0)
            assert not admitted.done()
            assert worker.calls == 1
        finally:
            worker.release.set()
        assert (await admitted).status_code == 200
        assert worker.calls == 2

    asyncio.run(run())


def test_queue_and_upload_deadlines(monkeypatch):
    async def block():
        await asyncio.Event().wait()

    async def run():
        worker = Worker()
        worker.release.set()
        call = route(worker, max_queue=1)
        upload = asyncio.create_task(call(request(receive=block)))
        await asyncio.sleep(0)
        assert (await call(request(None))).status_code == 503
        upload.cancel()
        with pytest.raises(asyncio.CancelledError):
            await upload
        monkeypatch.setattr(server, "UPLOAD_SECONDS", 0)
        assert (await call(request(receive=block))).status_code == 408
        monkeypatch.setattr(server, "UPLOAD_SECONDS", 1)
        assert (await call(request(b" " * (server.MAX_BODY + 1)))).status_code == 413
        assert (await call(request(b"["))).status_code == 422
        assert (await call(request())).status_code == 200
        assert worker.calls == 1

    monkeypatch.setattr(gate, "QUEUE_SECONDS", 0)
    asyncio.run(run())


def test_queue_preserves_order_and_capacity():
    async def run():
        worker = Worker()
        worker.release.set()
        call = route(worker, concurrency=2, max_queue=2)
        order = []
        active = asyncio.Event()

        def upload(number):
            async def read():
                order.append(number)
                if number < 2:
                    await active.wait()
                return {"type": "http.request", "body": BODY}

            return request(receive=read)

        tasks = [asyncio.create_task(call(upload(i))) for i in range(4)]
        await asyncio.sleep(0)
        assert order == [0, 1]
        assert (await call(request(None))).status_code == 503
        active.set()
        assert all(x.status_code == 200 for x in await asyncio.gather(*tasks))
        assert order == [0, 1, 2, 3]
        assert worker.calls == 4

    asyncio.run(run())


def test_recheck_after_upload_and_while_waiting(monkeypatch):
    psutil = pytest.importorskip("psutil")
    mem = SimpleNamespace(rss=1, available=20)
    monkeypatch.setattr(psutil.Process, "memory_info", lambda self: mem)
    monkeypatch.setattr(psutil, "virtual_memory", lambda: mem)

    async def run():
        worker = Worker()
        worker.release.set()
        call = route(worker, max_queue=1, max_rss_bytes=2, min_available_bytes=20)
        released = asyncio.Event()

        async def upload():
            await released.wait()
            return {"type": "http.request", "body": BODY}

        first = asyncio.create_task(call(request(receive=upload)))
        second = asyncio.create_task(call(request(None)))
        await asyncio.sleep(0)
        assert not first.done() and not second.done()
        mem.rss = 2
        released.set()
        assert (await first).status_code == (await second).status_code == 503
        assert (await call(request(None))).status_code == 503
        mem.rss = 1
        mem.available = 19
        assert (await call(request(None))).status_code == 503
        mem.available = 20
        assert (await call(request())).status_code == 200
        assert worker.calls == 1

    asyncio.run(run())


def test_memory_errors_fail_closed(monkeypatch):
    psutil = pytest.importorskip("psutil")

    def failed(self):
        raise psutil.AccessDenied()

    monkeypatch.setattr(psutil.Process, "memory_info", failed)
    call = route(max_rss_bytes=2)
    assert asyncio.run(call(request(None))).status_code == 503


def test_local_pressure_signal_and_status():
    pytest.importorskip("psutil")
    pytest.importorskip("prometheus_client")
    api = import_module("test_worker_metrics")
    with api.listener(server.create_app(None, metrics=True, max_rss_bytes=1)) as url:
        response = api.requests.post(
            url + "/run_code", data=BODY, headers={"Content-Type": "application/json"}, timeout=5
        )
        assert response.status_code == 503
        stats = api.scrape(url)
        assert stats["wasmer_rl_rejections_total", (("reason", "rss"),)] == 1
        assert stats["wasmer_rl_waiting_jobs", ()] == 0
        assert stats["wasmer_rl_active_jobs", ()] == 0
