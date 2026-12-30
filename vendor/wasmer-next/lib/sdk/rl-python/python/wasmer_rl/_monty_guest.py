"""Source loaded only into the WASIX interpreter by wasmer_rl.monty."""

import ast
import contextlib
import json
import sys

if sys.platform != "wasix":
    raise RuntimeError("WASIX guest required")

lookup = globals()["external_lookup"]
LIMIT = 65536


def encode(value):
    raw = json.dumps(value, allow_nan=False, separators=(",", ":")).encode()
    if len(raw) > LIMIT:
        raise ValueError("message limit")
    return raw


def remote(name, args, kwargs):
    reply = lookup("lookup", encode([name, args, kwargs]))
    if not reply:
        raise RuntimeError("external call failed")
    return json.loads(reply)


class Scope(dict):
    def __missing__(self, name):
        if name not in bindings:
            raise KeyError(name)
        if bindings[name]:
            return lambda *args, **kwargs: remote(name, args, kwargs)
        self[name] = remote(name, None, None)
        return self[name]


_lookup_hook = Scope.__missing__
_lookup_code = _lookup_hook.__code__
_absent = object()
_owned_hook = _lookup_hook


def configure_lookups():
    # Keep the original globals and each function's own builtins. Without
    # grants, let CPython handle misses without entering a Python method.
    global _owned_hook
    if _owned_hook is None:
        return
    # Inspect the raw attribute without invoking a guest descriptor. Once
    # guest code edits the hook, leave that class alone for this checkout.
    current = Scope.__dict__.get("__missing__", _absent)
    if current is not _owned_hook:
        _owned_hook = None
    elif bindings and _owned_hook is _absent:
        Scope.__missing__ = _lookup_hook
        _owned_hook = _lookup_hook
    elif not bindings and _owned_hook is _lookup_hook:
        # Reading a function's code is audited. If inspection is denied, or
        # the audit callback itself changed the class, keep the guest's hook.
        try:
            code = _lookup_hook.__code__
        except Exception:  # noqa: BLE001 - an optional optimization must fail closed
            _owned_hook = None
            return
        if code is not _lookup_code or Scope.__dict__.get("__missing__") is not _lookup_hook:
            _owned_hook = None
            return
        del Scope.__missing__
        _owned_hook = _absent


class Stream:
    def __init__(self, name):
        self.name = name

    def write(self, text):
        global remaining
        remaining -= len(text) + 1
        if remaining < 0:
            raise ValueError("print limit")
        if text:
            if events and events[-1][0] == self.name:
                events[-1][1] += text
            else:
                events.append([self.name, text])
        return len(text)

    def flush(self):
        pass


def run(code):
    tree = ast.parse(code, filename=filename)
    # Evaluate the final expression exactly once. Preserve the session globals.
    if tree.body and isinstance(tree.body[-1], ast.Expr):
        expr = ast.Expression(tree.body.pop().value)
    else:
        expr = None
    exec(compile(tree, filename, "exec"), scope)  # noqa: S102 - only in the guest
    if expr is not None:
        return eval(compile(expr, filename, "eval"), scope)
    return None


scope = Scope(__name__="__main__")
response = b""
while request := lookup("feed", response):
    code, inputs, bindings, filename, *cell = json.loads(request)
    configure_lookups()
    scope.update(inputs)
    events = []
    remaining = LIMIT
    try:
        with contextlib.redirect_stdout(Stream("stdout")), contextlib.redirect_stderr(Stream("stderr")):
            value = run(code)
            if cell and value is not None:
                value = repr(value)
        response = encode([None, value, events])
    except Exception as exc:  # noqa: BLE001 - forward the guest failure to the client
        error = [type(exc).__name__, str(exc)[:1024]]
        try:
            response = encode([*error, events])
        except ValueError:
            response = encode([*error, []])
result = b""
