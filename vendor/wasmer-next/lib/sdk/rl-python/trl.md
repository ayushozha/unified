# Train with Hugging Face TRL

Install the Wasmer RL wheel with the `gym` extra and run this example from the SDK directory. The adapter needs Gymnasium, and imports no training framework.

```python
from functools import partial
import json
from pathlib import Path
from wasmer_rl import Program
from wasmer_rl.trl import WasmerEnvironment

world = Program(Path("../world/tests/fixtures/episode.wat").read_bytes()).create()
factory = partial(WasmerEnvironment, world, actions=2, max_turns=2)
env = factory()
env.reset(seed=4)
assert json.loads(env.step(1))["observation"] == 5
assert json.loads(env.step(0))["truncated"]
assert env.get_reward() == 1.0
```

Pass `environment_factory=factory` to [GRPOTrainer](https://huggingface.co/docs/trl/grpo_trainer). In TRL 1.18.0 this experimental interface uses a separate environment for each sample. The trainer appends the JSON returned by `reset` to the user message, registers `step` as the model tool and calls `get_reward` to score the rollout. Each reset creates a fresh branch from the original template. An invalid action consumes no turn. A guest failure invalidates the score until reset. An early stop earns the sum of the rewards received so far. Once the world terminates or the turn limit expires, the score stays readable and further actions require a reset.

## Reproduce the CPU check

Use a separate Python environment. The measured run used Python 3.13.14, Gymnasium 1.4.0, torch 2.15.0, TRL 1.18.0, transformers 5.27.1, datasets 5.2.0, accelerate 1.15.0 and PEFT 0.21.3. Set `QWEN_ROOT` to a local copy of [Qwen2.5-0.5B-Instruct at the tested revision](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/tree/7ae557604adf67be50417f59c2c2f167def9a775), including the tokenizer and configuration. The script checks the weight file digest and disables remote model code.

```sh
HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 VECLIB_MAXIMUM_THREADS=4 python -Bu examples/trl_update.py
```

The model samples two legal single-token actions in each of eight worlds. A custom rollout function feeds the first observation back to the model and invokes the environment directly. The final decision receives the whole episode reward. The script checks each return, a finite nonzero gradient, a change in the rank-eight [LoRA adapters](https://huggingface.co/docs/peft/en/package_reference/lora) and unchanged base weights. It discards the training directory. See [the measured run](../../../../../records/INT-04/04-trainer-step.json).

This small fixture checks the trainer connection. Free-form tool-call parsing, language-model quality and full ChronoLab training are outside this check. To time just the environment on macOS, run `python benchmarks/wlk/trl_steps.py` from the repository root.
