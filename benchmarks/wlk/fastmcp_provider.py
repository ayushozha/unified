"""Benchmark real in-process CodeMode requests with two approved tool calls."""

import asyncio
import hashlib
from time import perf_counter_ns

from fastmcp import Client, FastMCP
from fastmcp.experimental.transforms.code_mode import CodeMode, MontySandboxProvider
from measure import save, step_summary
from python_world import footprint
from wasmer_rl.code_mode import WasmerSandboxProvider

COUNT = 6


async def series(provider):
    start = footprint()
    begin = perf_counter_ns()
    server = FastMCP("Arithmetic")
    seen = []

    @server.tool
    async def add_one(n: int) -> dict:
        seen.append(n)
        return {"value": n + 1}

    server.add_transform(CodeMode(sandbox_provider=provider, max_tool_calls=2))
    digest = hashlib.sha256()
    samples = []
    async with Client(server) as client:
        setup = perf_counter_ns() - begin
        for i in range(COUNT):
            src = (
                f"first=await call_tool('add_one',{{'n':{i}}})\n"
                "second=await call_tool('add_one',{'n':first['value']})\n"
                "return second['value']"
            )
            t = perf_counter_ns()
            reply = await client.call_tool("execute", {"code": src})
            samples.append(perf_counter_ns() - t)
            if reply.is_error or reply.content[0].text != str(i + 2) or seen != [i, i + 1]:
                raise ValueError("unexpected CodeMode result")
            digest.update(reply.content[0].text.encode())
            seen.clear()
        end = footprint()
    return dict(
        step_summary(
            [
                {
                    "start": start,
                    "live": end,
                    "setup_ns": setup,
                    "cold": samples[0],
                    "warm": samples[1:],
                    "elapsed_ns": sum(samples[1:]),
                }
            ]
        ),
        sha256=digest.hexdigest(),
    )


async def main():
    before = await series(MontySandboxProvider())
    after = await series(WasmerSandboxProvider())
    save(
        "INT-12",
        __file__,
        before,
        after,
        [
            {
                "name": "Official client replies and two-step dispatch",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified {COUNT} successful execute requests per provider. Both calls received exactly the expected arguments.",
            }
        ],
        "Use the release SDK, fastmcp[code-mode]==3.4.16 and the pinned WASMER_TEST_FILES. "
        "Compare the built-in Monty provider with the Wasmer integration sequentially. One in-process "
        "client per provider, one fresh sandbox per execute. Warm timings include sandbox setup, "
        "two awaited tool calls and result conversion. Measure host physical footprint and RSS while "
        "the client is live. Peaks and compression were not measured. This is a short latency smoke test.",
    )


if __name__ == "__main__":
    asyncio.run(main())
