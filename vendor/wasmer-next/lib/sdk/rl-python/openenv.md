# Run OpenEnv on a Wasmer world

Install the SDK with the `openenv` extra in an isolated Python environment. This example uses [OpenEnv](https://huggingface.co/docs/openenv/index) 0.3.0 and the SDK's discrete world interface. Run it from the SDK directory.

```python
import asyncio
from pathlib import Path
from wasmer_rl import World
from wasmer_rl.openenv import WasmerOpenEnvClient, WasmerOpenEnvProvider

async def run():
    world = World.create(Path("../world/tests/fixtures/episode.wat").read_bytes())
    provider = WasmerOpenEnvProvider(world, actions=4, max_sessions=2)
    try:
        owner = await WasmerOpenEnvClient.from_env(
            "wasmer/world", use_docker=False, provider=provider
        )
        async with owner, WasmerOpenEnvClient(base_url=provider.base_url) as sibling:
            await owner.reset(seed=5)
            await sibling.reset(seed=8)
            result = await owner.step(1)
            assert (result.observation.value, result.reward, result.done) == (6, 1.0, False)
            assert (await sibling.state()).step_count == 0
            assert (await sibling.step(0)).observation.value == 8
    finally:
        provider.stop()

asyncio.run(run())
```

The supplied runtime replaces the Docker or UV launch. The repository name is a label. The provider wraps an already chosen Wasmer world and never downloads a Space, starts an image, or runs an arbitrary Python project. Use a bounded guest with integer actions and the SDK reset and step exports. Wasmer's terminal and time-limit flags appear on `result.observation` as `terminated` and `truncated`.

Each WebSocket receives its own branch. Set the session limit before startup. An extra connection receives a capacity error and closes, which can surface as an already closed socket on its first send. Use one server worker. The server accepts no environment overrides and listens only on IPv4 loopback. Treat its randomized base URL as private. Browser origins and unrelated paths are rejected. The SDK exposes the WebSocket API and health check only. It does not supervise unbounded guest instructions.

Close additional clients before the owner. The owner stops the server when closed. A `finally` block also covers failures while connecting. The provider can be restarted with a new URL.

Run `python benchmarks/wlk/openenv_steps.py` from the repository root on macOS. The comparison includes the WebSocket round trip, serialization and dispatch. The direct baseline uses the same compiled world without a server.
