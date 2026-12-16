# Prime Verifiers with private Wasmer state

Install the SDK with the `verifiers` extra in a dedicated Python environment. It selects the classic `StatefulToolEnv` API from Verifiers 0.3.1. Prime's v1 API has a different environment model. Run this example from the SDK directory.

```python
import asyncio
from pathlib import Path
from datasets import Dataset
from verifiers import legacy as vf
from verifiers.legacy.types import ToolCall
from wasmer_rl import World
from wasmer_rl.verifiers import WasmerStatefulToolEnv

def advance(action: int, *, world) -> int:
    """Add an integer to the current counter."""
    return world.step(action)[0]

async def run():
    template = World.create(Path("../world/tests/fixtures/episode.wat").read_bytes())
    template.reset(seed=5)
    data = Dataset.from_list([{"question": "Advance by one.", "answer": "6"}])
    env = WasmerStatefulToolEnv(template, [advance], dataset=data)
    state = await env.setup_state(vf.State())
    try:
        call = ToolCall(id="a", name="advance", arguments='{"action":1}')
        result = await env.env_response([vf.AssistantMessage(tool_calls=[call])], state)
        assert result[0].content == "6"
        assert template.step(0)[0] == 5
    finally:
        await env.release_world(state)

asyncio.run(run())
```

Normally [Verifiers](https://docs.primeintellect.ai/verifiers/environments) runs the setup, response and cleanup hooks in its rollout loop. The example drives them manually to stay offline. Every rollout forks the original template. The host supplies trusted callbacks that accept the hidden `world` keyword. The model cannot select a different branch. Tools must validate their own inputs and return only information the model may see. Avoid blocking calls inside synchronous tools. A caller-supplied error formatter must keep private data out of messages.

The included tests exercise the actual rollout and rubric with scripted local model responses. To measure dispatch overhead on macOS, run `python benchmarks/wlk/verifiers_tools.py` from the repository root.

## A private Python notebook for each rollout

Select `WasmerPythonEnv` to expose the Python tool. Set `WASMER_TEST_FILES` to the directory containing the pinned `examples/python--python@3.13.5.webc` or pass its bytes as `package`. The runtime validates its digest. The interpreter starts on the first cell. It uses a private offline filesystem and receives no application tools. The code below uses Prime's real tool dispatcher.

```python
import asyncio
import json
from datasets import Dataset
from verifiers import legacy as vf
from verifiers.legacy.types import ToolCall
from wasmer_rl.verifiers import WasmerPythonEnv

async def notebook():
    data = Dataset.from_list([{"question": "Multiply six by seven.", "answer": "42"}])
    env = WasmerPythonEnv(dataset=data)
    state = await env.setup_state(vf.State())
    try:
        calls = [
            ToolCall(id=str(i), name="python", arguments=json.dumps({"code": source}))
            for i, source in enumerate(["x = 6", "x * 7"])
        ]
        response = await env.env_response([vf.AssistantMessage(tool_calls=calls)], state)
        assert response[1].content == "Out[2]: 42"
    finally:
        await env.release_python(state)

asyncio.run(notebook())
```

A cell can print, import the packaged standard library and leave variables for later cells. Python renders a final expression once inside the guest. Syntax and ordinary runtime errors appear in tool output. A rejected oversized request leaves the previous cell count intact. Runtime failures stop the rollout with a sandbox error. The framework's cleanup hook cancels outstanding work and waits for the owner thread. Manual users must call `release_python` even after failure.

The default 300 second deadline covers the entire session, including time spent waiting for more inputs. The native exchange limit admits up to 63 completed cells and each encoded message must fit in 65,536 bytes. Use a separate rollout when that budget ends. A new session has no earlier variables. The local adapter does not create a hosted Prime sandbox.

Measure startup and subsequent cells separately with `python benchmarks/wlk/verifiers_python.py` on macOS. Direct and framework timings use the same pinned Python guest.
