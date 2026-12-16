"""Exercise the real FastMCP client, catalog and execution transform."""

import asyncio
import contextvars
from importlib import import_module

import pytest
from wasmer_rl.code_mode import WasmerSandboxProvider
from wasmer_rl.monty import MontyRuntimeError


@pytest.mark.parametrize("backend", ["upstream", "wasix"])
def test_fastmcp_client_scoped_tools_and_limits(backend):
    mcp = pytest.importorskip("fastmcp")
    transforms = import_module("fastmcp.experimental.transforms.code_mode")
    if backend == "upstream":
        pytest.importorskip("pydantic_monty")
        provider = transforms.MontySandboxProvider()
    else:
        provider = WasmerSandboxProvider()

    server = mcp.FastMCP("Math")
    seen = []

    @server.tool
    async def square(n: int) -> dict:
        seen.append(n)
        return {"value": n * n}

    @server.tool(auth=lambda _: False)
    def hidden() -> str:
        seen.append("hidden")
        return "forbidden"

    server.add_transform(transforms.CodeMode(sandbox_provider=provider, max_tool_calls=2))

    async def exercise():
        async with mcp.Client(server) as client:
            names = {tool.name for tool in await client.list_tools()}
            assert "execute" in names and "hidden" not in names and "square" not in names

            async def run(code):
                return await client.call_tool("execute", {"code": code}, raise_on_error=False)

            first = "a=await call_tool('square',{'n':3})\n"
            second = "b=await call_tool('square',{'n':a['value']})\n"
            result = await run(first + second + "return b['value']")
            assert not result.is_error and result.content[0].text == "81"
            assert seen == [3, 9]
            for source in (
                "return await call_tool('missing',{})",
                "return await call_tool('hidden',{})",
                "return await call_tool('square',{})",
            ):
                assert (await run(source)).is_error
            assert seen == [3, 9]
            assert (await run(first + second + first)).is_error
            assert seen == [3, 9, 3, 9]
            final = await run(first + "a['value']")
            assert not final.is_error and final.content[0].text == "9"
            assert seen == [3, 9, 3, 9, 3]

    asyncio.run(exercise())


def test_sync_and_async_tools_share_context_without_blocking_loop():
    async def exercise():
        key = contextvars.ContextVar("key")
        key.set("client")
        loop = asyncio.get_running_loop()

        def sync(n):
            return [key.get(), n + 2]

        async def check(values, *, by):
            assert asyncio.get_running_loop() is loop
            return [*values, key.get(), by]

        provider = WasmerSandboxProvider()
        output = await provider.run(
            "a=await sync(seed)\nreturn await check(a,by=5)",
            inputs={"seed": 2},
            external_functions={"check": check, "sync": sync},
        )
        assert output == ["client", 4, "client", 5]

    asyncio.run(exercise())


def test_fresh_workspace_and_private_host(monkeypatch):
    monkeypatch.setenv("CODE_MODE_HOST_ONLY", "test sentinel")

    async def exercise():
        provider = WasmerSandboxProvider()
        assert (
            await provider.run(
                "import os\nopen('/workspace/data','w').close()\nreturn os.getenv('CODE_MODE_HOST_ONLY')"
            )
            is None
        )
        assert await provider.run("import os\nos.path.exists('/workspace/data')") is False

    asyncio.run(exercise())


def test_cancel_pending_tool_and_cleanup():
    async def exercise():
        started = asyncio.Event()
        finished = asyncio.Event()
        seen = []

        async def pause():
            started.set()
            try:
                await asyncio.sleep(60)
            finally:
                finished.set()

        provider = WasmerSandboxProvider()
        job = asyncio.create_task(
            provider.run(
                "await pause()\nawait late(1)", external_functions={"pause": pause, "late": seen.append}
            )
        )
        await asyncio.wait_for(started.wait(), timeout=20)
        job.cancel()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(job, timeout=8)
        await asyncio.wait_for(finished.wait(), timeout=2)
        assert not seen
        assert await provider.run("return 2+4") == 6

    asyncio.run(exercise())


def test_cancel_during_guest_wait():
    async def exercise():
        entered = asyncio.Event()

        async def mark():
            entered.set()

        provider = WasmerSandboxProvider()
        job = asyncio.create_task(
            provider.run("import time\nawait ready()\ntime.sleep(30)", external_functions={"ready": mark})
        )
        await asyncio.wait_for(entered.wait(), timeout=20)
        await asyncio.sleep(0.04)
        start = asyncio.get_running_loop().time()
        job.cancel()
        with pytest.raises(asyncio.CancelledError):
            await job
        assert asyncio.get_running_loop().time() - start < 8

    asyncio.run(exercise())


def test_reject_bad_names_handlers_and_deadlines():
    for invalid in (True, 0, -1, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="deadline"):
            WasmerSandboxProvider(timeout=invalid)
    provider = WasmerSandboxProvider()
    for args in (
        {"external_functions": {"bad": 0}},
        {"inputs": {"for": 1}},
        {"inputs": {"__builtins__": None}},
        {"inputs": []},
        {"external_functions": {"bad name": str}},
    ):
        with pytest.raises((TypeError, ValueError)):
            asyncio.run(provider.run("return 1", **args))


def test_redaction_and_revoked_tool():
    async def exercise():
        def failed():
            raise ValueError("private sentinel")

        provider = WasmerSandboxProvider()
        with pytest.raises(MontyRuntimeError, match="external call failed") as error:
            await provider.run("return await call()", external_functions={"call": failed})
        assert "private sentinel" not in str(error.value)
        with pytest.raises(MontyRuntimeError, match="NameError"):
            await provider.run("return await call()")

    asyncio.run(exercise())


def test_fastmcp_client_cancels_the_actual_request():
    mcp = pytest.importorskip("fastmcp")
    transforms = import_module("fastmcp.experimental.transforms.code_mode")
    errors = import_module("mcp.shared.exceptions")

    async def exercise():
        server = mcp.FastMCP("Cancellation")
        started = asyncio.get_running_loop().create_future()
        stopped = asyncio.Event()

        @server.tool
        async def pause(ctx: mcp.Context) -> str:
            started.set_result(ctx.request_context.request_id)
            try:
                await asyncio.sleep(45)
                return "unexpected"
            finally:
                stopped.set()

        server.add_transform(transforms.CodeMode(sandbox_provider=WasmerSandboxProvider()))
        async with mcp.Client(server) as client:
            params = {"code": "return await call_tool('pause', {})"}
            job = asyncio.create_task(client.call_tool("execute", params, raise_on_error=False))
            request_id = await asyncio.wait_for(started, timeout=20)
            await client.cancel(request_id)
            await asyncio.wait_for(stopped.wait(), timeout=8)
            with pytest.raises(errors.McpError, match="cancelled"):
                await asyncio.wait_for(job, timeout=8)
            assert await client.ping()

    asyncio.run(exercise())
