# Wasmer RL for Python

Create independent branches of a WebAssembly program from Python 3.11 or
later. The package embeds the local Wasmer World runtime. It needs no
network service or registry account.

From this directory, build a wheel using the repository Rust nightly
toolchain and install that wheel into your current virtual environment.

```sh
RUSTUP_TOOLCHAIN=nightly maturin build --release --locked --out dist
python -m pip install dist/wasmer_rl-*.whl
```

```python
from wasmer_rl import World

builder = World.builder("""
(module
  (memory (export "memory") 1 2)
  (func (export "add") (param i32) (result i32)
    (i32.store (i32.const 0)
      (i32.add (i32.load (i32.const 0)) (local.get 0)))
    (i32.load (i32.const 0))))
""").pages(2).fuel(1000)
program = builder.compile()
world = program.create()
assert world.call("add", 5) == 5
saved = world.snapshot()
view = memoryview(saved)
child = world.fork()
assert child.call("add", 7) == 12
child.rewind(saved)
assert child.call("add", 1) == 6
assert view.readonly and view[0] == 5
view.release()
```

To read image, audio and tensor observations as NumPy arrays, see [observation frames](frames.md).

Use `World.create(source, pages=2, fuel=1000)` for a single environment.
Use `World.builder(source).pages(2).fuel(1000).compile()` for repeated creation.
Each builder method returns a new configuration and leaves the original intact.

Pass WAT text or Wasm bytes to `Program`. A guest needs one exported
private memory. Imports, tables, start functions and passive segments
are unsupported. Use trusted compilation inputs. Each call has a separate
instruction budget, which does not limit time spent compiling. A trap or
budget failure leaves the last successful snapshot intact.

Numeric arguments must match the named export. Results are `None` for
no return values, a number for a single return value or a tuple for
several. Missing functions raise `KeyError`. Invalid argument counts raise
`TypeError`. An exhausted instruction budget raises `TimeoutError`.

The interpreter lock is released during compilation and execution. Run
different branches on different workers. Concurrent access to a single
busy branch can raise `RuntimeError`. A memory view borrows an immutable
checkpoint directly and keeps it alive until released. It never tracks
later changes to a live world.

## Episodes

For scalar environments export `reset(i64) -> i32` and
`step(i32) -> (i32, f64, i32, i32)`. The [example guest](../world/tests/fixtures/episode.wat)
uses the seed to initialize its state. Python receives
`observation, info = world.reset(seed=42)` followed by
`observation, reward, terminated, truncated, info = world.step(action)`.
The episode position is in `info["step"]`. An omitted seed selects zero.
Reset or rewind after either stop flag. A failed reset, non-finite reward,
non-binary flag or trap leaves the current episode unchanged.

Plain modules without a reset export still support `world.reset()`.
Use `call` for low-level exports. It does not update the episode position.

## Several agents

`wasmer_rl.multi_agent` runs each agent as Python in a sandbox of its own, joined to its
peers and a referee by a virtual switch. `ParallelWorlds` follows PettingZoo's parallel API
and `CycleWorlds` its agent-environment-cycle API; PettingZoo is not required.

```python
from wasmer_rl.multi_agent import ParallelWorlds, full_mesh

agents = {"a": source + "\nmain(Agent)\n", "b": source + "\nmain(Agent)\n"}
with ParallelWorlds(python_webc, source + "\nmain(Referee)\n", agents, grants=full_mesh(agents)) as env:
    observations, infos = env.reset(seed=7)
    while env.agents:
        observations, rewards, terminations, truncations, infos = env.step(policy(observations))
```

A seed fixes the order in which messages arrive. `env.last_step` has that order, the messages,
the refused sends and a digest of the episode. See [the guide](../multi-agent/README.md) for
guest programs, grants, limits and faults.

## Parallel steps

`pool = Pool(world, 4, workers=2)` forks four independent copies of the
current world. Use `pool.step_batch([1, 0, 1, 0])` for four ordered step
tuples. Worker threads run guest calls without the Python interpreter lock.
Each worker keeps a private Wasmer store. Worker count defaults to the smaller
of available host threads and batch size.

`pool.reset_batch([10, None, None, 13])` starts new episodes for the first
and fourth worlds. Skipped lanes return `None`. Supply one action or seed
entry per world. If any lane fails the whole batch stays at the previous
step. Errors identify the first failing lane, counting from zero.

## Gymnasium

Install the optional `gym` extra or add `gymnasium>=1.1,<2` to the environment
that contains the local wheel. The base SDK works without Gymnasium.

```python
from wasmer_rl.gymnasium import WorldEnv, WorldVectorEnv

# The guest must implement the reset and step exports above.
env = WorldEnv(world, actions=4)
obs, info = env.reset(seed=12)
obs, reward, terminated, truncated, info = env.step(1)
env.close()

envs = WorldVectorEnv(world, actions=4, num_envs=3)
observations, infos = envs.reset(seed=10)
observations, rewards, terminated, truncated, infos = envs.step([1, 0, 1])
finished = terminated | truncated
if finished.any():
    observations, infos = envs.reset(options={"reset_mask": finished})
envs.close()
```

Actions start at zero. Observations span signed 32-bit integers. A scalar
vector seed selects consecutive seeds, starting with the supplied value.
An unspecified seed selects zero in each lane. Automatic reset is disabled.
After a stop, reset all finished lanes before the next step. These
environments have no visual renderer.

## Local checkpoints

Call `world.save("turn.wchk")` to publish a sparse compressed file.
Recreate the world with the same source bytes, limits, architecture and
compatible engine, then call `world.restore("turn.wchk")`. The file contains
guest memory and private globals, the current step and the stop state.
Saving replaces the previous file after the write succeeds. An invalid
checkpoint leaves the world unchanged.

Keep these files private. Only restore trusted files. The archive checksum
detects corruption and provides no encryption or proof of origin.

## Compare recorded runs offline

Use the installed `wasmer-rl verify-parity guest.wasm episodes.jsonl --expect-runs 1000`
command. Supply trusted guest code, one JSON object per line, at least one
step per object and no more than 1 MiB per line including the line ending.
Each line starts a fresh episode. For example, a single recorded episode
from the test guest looks like this.

```json
{"seed":4,"initial":4,"steps":[{"action":1,"observation":5,"reward":1.0,"terminated":false,"truncated":false}]}
```

The optional count rejects incomplete recordings. The output is a JSON
summary with counts and the first difference, using one-based line and step
numbers. Step zero means reset. Exit status 0 means all exact comparisons
passed, 1 means a mismatch or guest failure, and 2 means invalid input.
The comparison covers visible episode outputs. It cannot prove equality
of hidden state. No customer recordings are bundled.

## Inspect changes and failed steps

`world.diff(snapshot)` compares the saved and current state of the same
compiled program. It reports memory changes at 4 KiB granularity, changes
to private guest globals and two pairs containing
the step number and stop bit. Global values may contain private guest data.

`wasmer_rl.trace(world, actions)` forks immediately, then consumes one action
at a time as the iterator advances. Each frame contains the action, result,
error and diff. A trap or invalid result yields a final error frame with
the prior state intact. Either stop flag ends the trace after that frame.
Tracing does a full memory comparison per step. Use plain `step` when
diagnostics are unnecessary.

## Cumulative agent budgets

`budget = AgentBudget(fuel=100000, calls=20)` creates a host account.
Attach it once with `world.attach_budget(budget)` before starting an agent.
`budget.remaining` returns the remaining fuel and call count. A zero limit
admits no calls. Fuel measures guest instructions, not elapsed CPU time.

Every started guest invocation costs a call, including seeded resets and
debug traces. A success charges the metered fuel. A trap consumes the full
allowance granted to that call because the last block can fail before
the next accounting point. Rejected arguments do not start a guest.

Forks share the account. A pool with a shared budget uses one worker in
input order. Failed batches preserve guest state but still consume work.
Budgets are host objects outside guest checkpoints, so rewinding or restoring
cannot replenish them. After a process restart, the host must reattach a
budget based on its own durable usage records before running the agent.

## Guest commands and Python code

For numeric modules, `world.exec("add", 2)` calls the same typed export as
`world.call("add", 2)`. For WASIX commands, provide local WebC archives.
Use a fresh sandbox for each independent workspace.

```python
from pathlib import Path
from wasmer_rl import World

python = Path("python--python@3.13.5.webc").read_bytes()
with World.sandbox([python], timeout_ms=120_000) as guest:
    result = guest.exec_code("print(input().upper())", stdin=b"hello\n")
    assert result["code"] == 0 and result["stdout"] == b"HELLO\n"

bash = Path("wasmer--bash@1.0.25.webc").read_bytes()
utils = Path("wasmer--coreutils@1.0.25.webc").read_bytes()
with World.sandbox([bash], dependencies={"wasmer/coreutils@1.0.25": utils}) as guest:
    result = guest.exec("bash", "-c", 'printf "%s" "$1"', "sh", "two words")
    assert result["stdout"] == b"two words"
```

The archive names above match the pinned test fixtures. Supply trusted
bytes for named dependencies when an archive cannot identify itself.
The loader uses a private directory and resolves dependencies offline.
Processes share the guest workspace until close. No host directory, host
environment variable or external network is granted. Only a shell you
explicitly start interprets shell syntax. Python runs in the guest.

`exec` and `exec_code` return an exit code, reason, binary stdout and stderr,
and a truncation flag for each stream. Check all of these before consuming
results. The sandbox defaults to 30 seconds and 1 MiB of retained output
per stream. A call can shorten its deadline with `timeout_ms`. Allow time
for first-use compilation. A command timeout does not undo prior writes.
Numeric module snapshots and fuel budgets do not apply to these processes.

## Restrict guest permissions

Pass a JSON string as `manifest` to `World.sandbox` to require explicit
grants. For example, after loading the trusted coreutils bytes above,
use the following manifest to expose only its echo command to the caller.

```python
import hashlib
import json

manifest = json.dumps({
    "package_sha256": [hashlib.sha256(utils).hexdigest()],
    "commands": ["echo"],
})
with World.sandbox([utils], manifest=manifest) as guest:
    assert guest.exec("echo", "ok")["stdout"] == b"ok\n"
```

In production, pin reviewed digests in a trusted configuration. Never
let an untrusted caller choose its own permissions. The archive list must
include every package and named dependency. Use lowercase hex SHA-256.
Unknown fields, path-like entrypoints and unsupported networks are errors.
Every grant is off by default in a supplied manifest. Set `stdin` or
`workspace` to true to allow command input or the private persistent
workspace. The optional network value is `disabled` or `loopback`. Loopback
is confined to the sandbox. Neither mode provides access to the host.

For [Python host calls](rpc.md) list exact tool names under `host_tools` as
well as granting `python` and stdin. For example, `"host_tools": ["ledger.read"]`
allows that name with no prefix match or wildcard expansion. Each name has a
128-byte UTF-8 limit. Supplying a manifest without `host_tools` denies every
host tool, including replies from earlier recordings. A tool must also be
provided by the host for live execution. This grant cannot open a socket.
To make host HTTP calls survive a crash without being sent twice, wrap them in
a [durable cassette](cassette.md).

The command list controls the top-level launches through this interface.
Trust the complete contents of each permitted package, including guest
commands it starts internally. Disabling the workspace removes that mount.
A program can still use its package files and temporary guest storage.
Omitting the manifest preserves the default behavior described above.

## Reuse resource settings

Use immutable `WorldConfig` objects. For example,
`WorldConfig(pages=2, fuel=100000, timeout_ms=50).create(source)` builds
a numeric world. Each page holds 64 KiB of linear memory. Use fuel for
repeatable scoring. The optional Unix deadline can interrupt a long call
and discard its writes. The timer excludes compilation, queueing and
snapshot creation. Wall time can vary under load. Native fuel leaves no
synthetic globals in snapshots. Checkpoints made with the earlier
middleware require the earlier runtime.

For a package, use
`WorldConfig(timeout_ms=30000, output_bytes=1024, manifest=manifest).sandbox([utils])`.
The same JSON permission rules described above apply. Numeric pages and
fuel cannot bound a tree of WASIX processes, so the package constructor
rejects them. A numeric guest has no filesystem or network. Its constructor
rejects package manifest and output settings. A mismatch is always an error.

## Verify an episode in memory

The SDK accepts [packed WPR1 frames](../world/README.md#borrowed-episode-frames)
in one immutable bytes object. The native verifier borrows the buffer until it
returns. It releases the interpreter lock and returns a JSON report. In this
example the program resets to 7, adds action 1 and returns observation 8,
reward 1 and two false stop flags.

~~~python
from struct import pack

frame = pack("<4sIQi", b"WPR1", 1, 7, 7) + pack("<iidB", 1, 8, 1.0, 0)
report = program.verify_parity_frames(frame, expected_runs=1)
~~~

Concatenate episodes in one buffer to verify multiple runs. Mutable bytearray
and memoryview objects are rejected. File-based verify_parity still reads JSON
lines.
