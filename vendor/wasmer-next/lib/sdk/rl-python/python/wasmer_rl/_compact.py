"""Optional compact Python dialect. Only the Wasm guest executes source."""

import ast
import sys
from functools import lru_cache
from time import monotonic

from . import monty as sdk
from ._native import Guest

# Limit host syntax processing before ast.parse. The source cache is local
# to a pool. Only the compiled interpreter image can outlive it.
MAX_SOURCE = 8192
MAX_PUNCTUATION = 512
MAX_MODULE = 8 << 20


@lru_cache(maxsize=1)
def _load(module):
    return Guest(module)


def interpreter(module):
    if type(module) is not bytes or len(module) > MAX_MODULE:
        raise ValueError("expected bounded Wasm bytes for compact mode")
    return _load(module)


def prepare(code):
    if len(code) > MAX_SOURCE or sum(not c.isalnum() and not c.isspace() for c in code) > MAX_PUNCTUATION:
        raise sdk.MessageLimitError("compact syntax limit")
    if "\0" in code:
        raise ValueError("invalid compact source")
    try:
        body = ast.parse(code, feature_version=(3, 11)).body
    except (SyntaxError, ValueError, RecursionError, OverflowError) as exc:
        raise sdk.MontySyntaxError("invalid compact source") from exc
    data = code.encode()
    split = len(data)
    if body and isinstance(body[-1], ast.Expr):
        expr = body[-1]
        # AST columns count UTF-8 bytes and lines count CR, LF and CRLF.
        prefix = data.replace(b"\r\n", b" \n").replace(b"\r", b"\n")
        lines = prefix.split(b"\n", expr.lineno - 1)
        split = len(prefix) - len(lines[-1]) + expr.col_offset
    return data, split


def feed(session, code, inputs, bindings, printer):
    if bindings:
        raise sdk.MontyRuntimeError("external grants are unavailable in the compact interpreter")
    if type(code) is not str or any(k.startswith("__") for k in inputs):
        raise ValueError("unsupported compact input")
    program, split = session._pool._prepare(code)
    request = program + b"\0" + sdk._encode(inputs) if inputs else program
    if len(request) > sdk.MAX_MESSAGE:
        raise sdk.MessageLimitError("message limit")
    if session._channel is None:
        session._channel = session._pool._compact.checkout()
        session._compact_used = True
        session._scope.clear()
    session._check()
    session._remaining -= 1
    try:
        output, value = session._channel.send(request, split, max(0, session._deadline - monotonic()))
        text = output.decode()
        result = sdk._decode(value) if value else None
    except TimeoutError:
        session._closed = True
        raise
    except (ValueError, RuntimeError, OverflowError, RecursionError):
        session._closed = True
        raise sdk.MontyRuntimeError("compact guest failed") from None
    session._record("compact", request, output, value)
    session._check()
    if text:
        if printer is None:
            sys.stdout.write(text)
        else:
            printer("stdout", text)
    session._check()
    return result
