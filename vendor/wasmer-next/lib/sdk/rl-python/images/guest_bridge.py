"""Synchronous POST adapters for ThreadWorldPool.call_bytes on the WASIX interpreter."""

import re
import sys
from contextvars import copy_context
from io import BytesIO

LIMIT = 32 * 1024
MIME = "application/octet-stream"


def _handler(path, invoke):
    if not re.fullmatch(r"/[a-zA-Z0-9/_.~-]*", path):
        raise ValueError("expected a literal ASCII path without a query")

    def call(body):
        if not isinstance(body, bytes) or len(body) > LIMIT:
            raise ValueError("expected a bounded byte request")
        return copy_context().run(invoke, body)

    return call


def _start(status):
    if type(status) is not int or not 100 <= status <= 599:
        raise ValueError("invalid response status")
    return bytearray(status.to_bytes(2, "big"))


def _append(response, chunk):
    if not isinstance(chunk, bytes) or len(chunk) > LIMIT - len(response):
        raise ValueError("expected a bounded byte response")
    response.extend(chunk)


def asgi_post(app, path):
    """Bind one ASGI route. All awaits must complete on the current turn."""

    def invoke(body):
        response = None
        delivered = complete = False

        async def receive():
            nonlocal delivered
            if delivered:
                if complete:
                    return {"type": "http.disconnect"}
                raise RuntimeError("waiting for disconnect needs asynchronous I/O")
            delivered = True
            return {"type": "http.request", "body": body, "more_body": False}

        async def send(event):
            nonlocal response, complete
            if event["type"] == "http.response.start" and response is None and not event.get("trailers"):
                response = _start(event["status"])
            elif event["type"] == "http.response.body" and response is not None and not complete:
                _append(response, event.get("body", b""))
                complete = not event.get("more_body", False)
            else:
                raise ValueError("invalid response event")

        scope = {
            "type": "http",
            "asgi": {"version": "3.0", "spec_version": "2.3"},
            "http_version": "1.1",
            "method": "POST",
            "scheme": "http",
            "path": path,
            "raw_path": path.encode(),
            "query_string": b"",
            "root_path": "",
            "headers": [
                (b"host", b"guest"),
                (b"content-type", MIME.encode()),
                (b"content-length", str(len(body)).encode()),
            ],
            "server": ("guest", 80),
            "client": None,
            "state": {},
        }
        task = app(scope, receive, send)
        try:
            task.send(None)
        except StopIteration:
            if not complete:
                raise ValueError("incomplete response") from None
            return bytes(response)
        else:
            task.close()
            raise RuntimeError("route requires asynchronous I/O")

    return _handler(path, invoke)


def wsgi_post(app, path):
    """Bind one WSGI route and close its iterable even on a rejected reply."""

    def invoke(body):
        response = None
        sent = False

        def write(chunk):
            nonlocal sent
            if response is None:
                raise ValueError("missing start_response")
            _append(response, chunk)
            sent = True

        def start_response(status, headers, exc_info=None):
            nonlocal response
            if exc_info is not None:
                if sent:
                    raise exc_info[1].with_traceback(exc_info[2])
            elif response is not None:
                raise ValueError("duplicate start_response")
            if not re.fullmatch(r"[1-5][0-9]{2} [^\r\n]*", status):
                raise ValueError("invalid response status")
            response = _start(int(status[:3]))
            return write

        env = {
            "REQUEST_METHOD": "POST",
            "SCRIPT_NAME": "",
            "PATH_INFO": path,
            "QUERY_STRING": "",
            "CONTENT_TYPE": MIME,
            "CONTENT_LENGTH": str(len(body)),
            "SERVER_NAME": "guest",
            "SERVER_PORT": "80",
            "SERVER_PROTOCOL": "HTTP/1.1",
            "HTTP_HOST": "guest",
            "wsgi.version": (1, 0),
            "wsgi.url_scheme": "http",
            "wsgi.input": BytesIO(body),
            "wsgi.errors": sys.stderr,
            "wsgi.multithread": False,
            "wsgi.multiprocess": False,
            "wsgi.run_once": False,
        }
        chunks = app(env, start_response)
        try:
            for chunk in chunks:
                if chunk != b"":
                    write(chunk)
            if response is None:
                raise ValueError("missing start_response")
            return bytes(response)
        finally:
            if hasattr(chunks, "close"):
                chunks.close()

    return _handler(path, invoke)
