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
