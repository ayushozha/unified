"""Runs the functions of ``wasmer_sdk.net.policy`` for the native core."""

from __future__ import annotations

import asyncio
import inspect
import ipaddress
import logging
from typing import Any, Callable, Mapping

from . import _native
from ._calls import _Calls
from .net import Connection, Question

_LOG = logging.getLogger("wasmer_sdk.net")


class _Decides:
    """One function of a policy, run on the event loop its sandbox was created on.

    The native core calls ``start`` and ``cancel`` from its own threads, and
    neither waits for the function. A function that fails refuses.
    """

    # The function's name in `policy`, for the log.
    _name: str

    def __init__(self, function: Callable[[Any], Any]) -> None:
        self._function = function
        self._calls = _Calls()

    def start(self, asked: Any, reply: Any) -> int:
        return self._calls.start(
            self._decide(asked, reply), lambda _: reply.answer(self._refused())
        )

    def cancel(self, call: int) -> None:
        self._calls.cancel(call)

    async def _decide(self, asked: Any, reply: Any) -> None:
        try:
            word = self._function(self._asked(asked))
            if inspect.isawaitable(word):
                word = await word
            answer = self._answer(word)
        except asyncio.CancelledError:
            reply.answer(self._refused())
            raise
        except Exception:
            _LOG.exception("a policy's `%s` function failed", self._name)
            answer = self._refused()
        reply.answer(answer)


class _ResolveHandler(_Decides, _native.ResolveHandler):
    _name = "resolve"

    @staticmethod
    def _asked(question: _native.PolicyQuestion) -> Question:
        return Question(question.name)

    @staticmethod
    def _refused() -> _native.ResolveAnswer:
        return _native.ResolveAnswer.REFUSE()

    @staticmethod
    def _answer(word: Any) -> _native.ResolveAnswer:
        if word is None or word is True:
            return _native.ResolveAnswer.PASS()
        if word is False:
            return _native.ResolveAnswer.REFUSE()
        if isinstance(word, (str, bytes)) or not _is_iterable(word):
            raise TypeError(
                "`resolve` returns True, False, None or a list of IP addresses, "
                f"not {word!r}"
            )
        # An address that cannot be read fails here, where the log names it.
        return _native.ResolveAnswer.ADDRESSES(
            addresses=[str(ipaddress.ip_address(address)) for address in word]
        )


class _ConnectHandler(_Decides, _native.ConnectHandler):
    _name = "connect"

    @staticmethod
    def _asked(connection: _native.PolicyConnection) -> Connection:
        return Connection(
            connection.transport,
            connection.address,
            connection.port,
            connection.name,
            connection.name_source,
        )

    @staticmethod
    def _refused() -> _native.ConnectAnswer:
        return _native.ConnectAnswer.REFUSE()

    @staticmethod
    def _answer(word: Any) -> _native.ConnectAnswer:
        if word is None or word is True:
            return _native.ConnectAnswer.PASS()
        if word is False:
            return _native.ConnectAnswer.REFUSE()
        if not isinstance(word, Mapping) or not word.keys() <= {"host", "port"}:
            raise TypeError(
                "`connect` returns True, False, None or where to connect instead, "
                f"as in {{'host': 'proxy.internal', 'port': 3128}}, not {word!r}"
            )
        host, port = word.get("host"), word.get("port")
        if host is not None and not isinstance(host, str):
            raise TypeError(f"`host` is a name or an IP address, not {host!r}")
        if port is not None and (
            isinstance(port, bool) or not isinstance(port, int) or not 0 < port < 65536
        ):
            raise ValueError(f"`port` is a port from 1 to 65535, not {port!r}")
        return _native.ConnectAnswer.TO(host=host, port=port)


def _is_iterable(value: Any) -> bool:
    try:
        iter(value)
    except TypeError:
        return False
    return True
