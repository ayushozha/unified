# veRL tool and reward manager

Install the SDK with its `verl` extra in a Python 3.11 or 3.12 environment. This integration targets veRL 0.10.0. Store your Wasmer module in a trusted local file on every worker. The host chooses the module, action count, maximum total steps and live tool capacity. Set `fuel` and `pages` in the configuration to override the SDK's instruction and memory limits.

## Try a branch

Run from the SDK directory. Each tool instance owns a fresh world. A branch inherits the current state and cumulative reward.

```python
import asyncio
import json
from wasmer_rl.verl import WasmerTool

settings = {
    "type": "native",
    "module_path": "../world/tests/fixtures/episode.wat",
    "actions": 4,
    "max_steps": 4,
    "max_instances": 2,
}

async def run():
    tool = WasmerTool(settings)
    parent, _ = await tool.create(create_kwargs={"seed": 5})
    try:
        await tool.execute(parent, {"actions": [1]})
        child, _ = await tool.branch(parent)
        try:
            response, score, _ = await tool.execute(child, {"actions": [1, 2]})
            assert json.loads(response.text)["observation"] == 9
            assert score == 3
            assert await tool.calc_reward(child) == 4
            assert await tool.calc_reward(parent) == 1
        finally:
            await tool.release(child)
    finally:
        await tool.release(parent)

asyncio.run(run())
```

Set the tool entry's `class_name` to `wasmer_rl.verl.WasmerTool` and its `config` to the settings above. Use an absolute module path in workers. veRL's default agent loop creates and releases a new instance for each call. Include the entire sequence of actions in that call. Custom loops can retain the instance and call `branch` on the host. Execute actions in order on one event loop. Each vector commits only on full success. A stale write fails if another writer committed or the instance was released. Invalid actions and guest traps leave the prior state intact.

## Score an action list independently

Import `wasmer_rl.verl` in each reward worker or include it in `VERL_USE_EXTERNAL_MODULES` so the registry sees the class. Use the following [reward loop](https://github.com/verl-project/verl/blob/main/docs/advance/reward_loop.rst) configuration, with the same module and limits as the tool.

```yaml
reward:
  reward_manager:
    source: register
    name: wasmer
  custom_reward_function:
    path: null
    reward_kwargs:
      module_path: /worker/episode.wasm
      actions: 4
      max_steps: 4
```

The final response must decode to a JSON list of discrete integer actions. Supply the same trusted seed in `extra_info.wasmer_seed` and the tool's create arguments. Both default to zero. The manager replays the list in a new world. It ignores model-supplied rewards. Invalid lists receive zero and `valid=false`. An actual zero reward has `valid=true`. Runtime failures propagate. The final valid response token receives the scalar reward. An empty mask is rejected.

The CPU tests cover veRL's actual loaders, tools, DataProto batches, the tokenizer and reward tensors. Distributed GPU training and networked Ray workers were not exercised. Run `python benchmarks/wlk/verl_tool.py` from the repository root on macOS for the direct versus tool measurements.
