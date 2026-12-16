# FastMCP CodeMode

The [FastMCP Code Mode provider](https://gofastmcp.com/docs/servers/transforms/code-mode) can run each Python request in a fresh offline WASIX guest. The host retains FastMCP's tool catalog, authorization checks, argument validation and call limit. No model service or network listener is required for the example.

Install the Wasmer Python SDK and `fastmcp==3.4.16`. Set `WASMER_TEST_FILES` to the fixture directory containing the pinned Python 3.13.5 WebC, or supply its bytes as `package`.

```python
import asyncio
from fastmcp import Client, FastMCP
from fastmcp.experimental.transforms.code_mode import CodeMode
from wasmer_rl.code_mode import WasmerSandboxProvider

server = FastMCP("Math")

@server.tool
async def square(n: int) -> dict:
    return {"value": n * n}

server.add_transform(CodeMode(
    sandbox_provider=WasmerSandboxProvider(timeout=30),
    max_tool_calls=2,
))

async def example():
    async with Client(server) as client:
        result = await client.call_tool("execute", {
            "code": "x = await call_tool('square', {'n': 9})\nreturn x['value']",
        })
        assert result.content[0].text == "81"

asyncio.run(example())
```

The provider accepts `run(code, *, inputs=None, external_functions=None)`. A final expression or an explicit return supplies the result. Guest prints are discarded. Use JSON values with string keys. No Python objects are deserialized on the host. An external call failure is reported generically so the guest does not receive a host traceback or secret.

## Operational boundaries

- The SDK runs a WASIX Python interpreter per request. Startup is part of the request deadline. Messages are limited to 64 KiB of encoded JSON. The native exchange limit is shared by session control and tool requests. Keep FastMCP's own call limit enabled.
- The timeout and cancellation signal stop the guest and request cancellation of pending asynchronous tools. A synchronous tool that has started in a thread must enforce its own timeout. Stopping a request cannot undo a side effect. There is no implicit retry.
- The provider does not emulate Monty's memory accounting or its allocation controls. Use host capacity limits before serving untrusted traffic. Authorize each tool independently, check arguments and avoid returning secrets.

For comparison with the built-in provider, install `fastmcp[code-mode]==3.4.16` in a separate environment. Its Monty dependency differs from the one used for the standalone 1.7 API tests. Run `python -m pytest tests/test_code_mode.py` here. On macOS run `python benchmarks/wlk/fastmcp_provider.py` from the repository root.
