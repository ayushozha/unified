"""Runs the functions of ``wasmer_sdk.net.routes`` for the native core."""

from __future__ import annotations

import asyncio
import inspect
import logging
from typing import Dict

from . import _native
from ._calls import _Calls
from .net import Handler, Request, Response

_LOG = logging.getLogger("wasmer_sdk.net")


class _RouteHandler(_native.RouteHandler):
    """One route's function, run on the event loop its sandbox was created on.

    The native core calls ``start`` and ``cancel`` from its own threads, and
    neither waits for the function.
    """

    def __init__(self, host: str, function: Handler) -> None:
        self._host = host
        self._function = function
        self._calls = _Calls()

    def start(self, request: _native.RouteRequest, reply: _native.RouteReply) -> int:
        return self._calls.start(
            self._answer(request, reply), lambda error: reply.fail(str(error))
        )

    def cancel(self, call: int) -> None:
        self._calls.cancel(call)

    async def _answer(
        self, request: _native.RouteRequest, reply: _native.RouteReply
    ) -> None:
        try:
            response = self._function(_request(request))
            if inspect.isawaitable(response):
                response = await response
            if not isinstance(response, Response):
                raise TypeError(
                    f"a route's function returns a `Response`, not `{type(response).__name__}`"
                )
            reply.respond(
                _native.RouteResponse(
                    status=response.status,
                    headers=[
                        _native.HttpHeader(name=name, value=value)
                        for name, value in response.headers
                    ],
                    body=response.body,
                )
            )
        except asyncio.CancelledError:
            reply.fail("the route's function was cancelled")
            raise
        except Exception as error:
            _LOG.exception("the route for `%s` failed", self._host)
            reply.fail(f"{type(error).__name__}: {error}")


def _request(request: _native.RouteRequest) -> Request:
    headers: Dict[str, str] = {}
    for header in request.headers:
        name = header.name.lower()
        sent = headers.get(name)
        headers[name] = header.value if sent is None else f"{sent}, {header.value}"
    return Request(request.method, request.url, headers, bytes(request.body))
