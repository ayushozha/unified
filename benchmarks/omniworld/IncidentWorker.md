# Run a local ChronoLab incident worker

Build the optimized engine, set `UNIFIED_OMNI_FIXTURES` to the verified mount directory in [Guest services](GuestServices.md), and run the paired experiment from this checkout.

```sh
cd benchmarks/omniworld/engine
cargo +nightly build --release --locked --bin wasmer8-omniworld
export UNIFIED_INCIDENT_WORKER="${CARGO_TARGET_DIR:-$PWD/target}/release/wasmer8-omniworld"
cd ../../..
python3 -B benchmarks/wlk/incident_worker.py
```

From `benchmarks/omniworld`, the trusted trainer can use the same worker directly.

```python
from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker

with IncidentWorker() as worker:
    worker.open(scenario("train", 0))
    reply = worker.turn("<python>reconcile()</python>")
    worker.save(0)
    worker.turn("<python>settle()</python>")
    worker.restore(0)
    worker.release(0)
```

Only send public tool responses to a policy. The worker accepts one bounded JSON line per command on a private pipe. The trusted client sends a two-element array containing a command and its argument. It never interprets text from the policy as a control command. The maximum frame size including the newline is 32 KiB. The worker announces its limits before accepting input.

Slots 0 through 8 can hold a common prefix and eight independent continuations. A worker with eleven slots also supports two optional [recovery points](RetryGroups.md) in slots 9 and 10. Saving replaces a slot. Restoring retains it and restores the terminal flag. Opening another case discards every slot. Use `grade()` on a finished incident only, and `stats()` to count all tool work including replay. Discard an interrupted group after a worker failure. An invalid protocol command, a failed process and a policy error are three different outcomes.

## Paired run on Apple M3 Max

The [raw result](../../records/RL-12h/02-experiment-and-benchmark.json) covers three compound cases with eight continuations each. Each continuation used an action, a service patch, a submit and a private grade. The SHA-256 digest of all 24 paired results matched. The driver uses known repairs to check execution. It does not sample a model.

| Metric | Reopen and replay | Restore shared prefix |
|---|---:|---:|
| Worker startup | 9.79 s | 9.85 s |
| Public tool calls | 144 | 81 |
| Fully graded branches/s including prefix creation | 3.023 | 4.046 |
| Warm branch p50 | 325.27 ms | 232.21 ms |
| Warm branch p95 | 350.73 ms | 239.27 ms |
| Warm branch p99 | 360.76 ms | 247.09 ms |
| Final worker physical footprint / RSS | 913.44 / 1050.84 MiB | 908.45 / 1045.88 MiB |

There were 23 warm samples per path. Their tails are descriptive only. The branch timer includes transport and private grading. Shared prefix creation is counted once in the group timer. The rates exclude worker startup and policy inference. Both modes executed serially. There were no system swapouts or compressions during these runs. There were 60 and 56 system swapins respectively. These counters cover all processes.
