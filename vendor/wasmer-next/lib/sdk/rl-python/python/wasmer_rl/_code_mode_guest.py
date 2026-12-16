"""FastMCP source wrapper. This file is interpreted inside WASIX only."""

import ast
import asyncio
import sys

if sys.platform != "wasix":
    raise RuntimeError("WASIX guest required")

bindings = globals()
program, values, functions = bindings["_request"]
dispatch = bindings["_dispatch"]


def proxy(name):
    async def call(*args, **kwargs):
        return dispatch(name, args, kwargs)

    return call


namespace = {name: proxy(name) for name in functions}
namespace.update(values)
# A CodeMode request may end in an expression or use a top-level return.
body = ast.parse(program, filename="<code-mode>").body
if body and isinstance(body[-1], ast.Expr):
    body[-1] = ast.copy_location(ast.Return(body[-1].value), body[-1])
module = ast.parse("async def _entry():\n    pass")
module.body[0].name = "<entry>"
if body:
    module.body[0].body = body
exec(compile(module, "<code-mode>", "exec"), namespace)  # noqa: S102 - offline WASIX interpreter only
asyncio.run(namespace["<entry>"]())
