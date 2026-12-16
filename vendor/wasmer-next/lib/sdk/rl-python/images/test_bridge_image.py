"""Run real framework routes in WASIX. Exercise invalid event sequences locally."""

import json
import sys
from contextvars import ContextVar
from pathlib import Path

import pytest
from guest_bridge import LIMIT, asgi_post, wsgi_post
from wasix_image import python_image


@pytest.fixture(scope="module")
def replies(fixtures, cache):
    program = "".join(
        Path(__file__).with_name(name).read_text() for name in ("guest_bridge.py", "bridge_apps.py")
    )
    with python_image("bridge", fixtures, cache) as run:
        return json.loads(
            run(
                program
                + """
import json
answers = []
for app, bind in [(fast, asgi_post), (flask, wsgi_post)]:
    post = bind(app, "/echo")
    values = [post(b"").hex(), post(bytes(range(256))).hex()]
    values.append(int.from_bytes(bind(app, "/missing")(b"")[:2], "big"))
    values.append(post(b"a" * (LIMIT-2)) == b"\\x00\\xc9" + b"a" * (LIMIT-2))
    try:
        post(b"x" * (LIMIT-1))
    except ValueError:
        values.append(post(b"ok").hex())
    answers.append(values)
print(json.dumps(answers))
"""
            )
        )


@pytest.mark.parametrize("index", [0, 1], ids=["fastapi", "flask"])
def test_post(replies, index):
    assert replies[index] == ["00c9", "00c9" + bytes(range(256)).hex(), 404, True, "00c96f6b"]


@pytest.mark.parametrize("bind", [asgi_post, wsgi_post])
def test_request_limits(bind):
    for path in ("", "echo", "/echo?key=1", "/\n"):
        with pytest.raises(ValueError):
            bind(None, path)
    for data in (None, "test", bytes(LIMIT + 1)):
        with pytest.raises(ValueError):
            bind(None, "/")(data)


def test_scope_and_chunks():
    counter = ContextVar("counter", default=0)

    async def route(scope, receive, send):
        assert counter.get() == 0 and not scope["state"]
        scope["state"]["key"] = 1
        counter.set(1)
        body = (await receive())["body"]
        assert (b"content-length", str(len(body)).encode()) in scope["headers"]
        await send({"type": "http.response.start", "status": 206})
        await send({"type": "http.response.body", "body": b"x", "more_body": True})
        await send({"type": "http.response.body", "body": body})
        assert (await receive())["type"] == "http.disconnect"

    post = asgi_post(route, "/")
    assert post(b"a") == b"\x00\xcexa"
    assert post(b"b") == b"\x00\xcexb"
    assert counter.get() == 0


START = {"type": "http.response.start", "status": 200}
BODY = {"type": "http.response.body"}


@pytest.mark.parametrize(
    "events",
    [
        [],
        [BODY],
        [START],
        [START, START],
        [START, BODY, BODY],
        [{**START, "status": 99}],
        [{**START, "trailers": True}],
        [START, {**BODY, "body": "text"}],
    ],
)
def test_invalid_asgi(events):
    async def route(scope, receive, send):
        for event in events:
            await send(event)

    with pytest.raises(ValueError):
        asgi_post(route, "/")(b"")


def test_suspended_coroutine_closes():
    class Suspend:
        def __await__(self):
            yield

    closed = []

    async def route(scope, receive, send):
        try:
            await Suspend()
        finally:
            closed.append(True)

    with pytest.raises(RuntimeError, match="asynchronous"):
        asgi_post(route, "/")(b"")
    assert closed == [True]


def test_wsgi_chunks_close():
    closed = []

    def route(env, start):
        start("200 OK", [])(b"prefix")
        try:
            yield env["wsgi.input"].read()
        finally:
            closed.append(True)

    post = wsgi_post(route, "/")
    assert post(b"ok") == b"\0\xc8prefixok"
    with pytest.raises(ValueError):
        post(bytes(LIMIT))
    assert closed == [True, True]


def test_wsgi_replacement():
    def route(env, start):
        write = start("200 OK", [])
        if env["CONTENT_LENGTH"] != "0":
            write(b"sent")
        try:
            raise LookupError()
        except LookupError:
            start("503 Unavailable", [], sys.exc_info())
        return [b"retry"]

    post = wsgi_post(route, "/")
    assert post(b"") == b"\x01\xf7retry"
    with pytest.raises(LookupError):
        post(b"trigger")


@pytest.mark.parametrize("statuses", [[], ["200 OK", "200 OK"], ["600 incorrect"], ["200"]])
def test_invalid_wsgi(statuses):
    def route(env, start):
        for status in statuses:
            start(status, [])
        return [b"ok"]

    with pytest.raises(ValueError):
        wsgi_post(route, "/")(b"")
