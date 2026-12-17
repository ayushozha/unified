# Guest service repairs

The host starts an incident with three small Python files. Only the active versions enter the guest. The host keeps the generator and any expected revisions. The guest runs the installed functions during normal orders and risk decisions.

| Guest file | Function | Role |
| --- | --- | --- |
| `/app/checkout.py` | `invoice(unit_cents, units)` | Compute a shipment's integer total. |
| `/app/pricing.py` | `quote(cost_cents, margin_cents)` | Set a unit price in cents. |
| `/app/risk.py` | `allow(score, threshold)` | Return a Boolean decision for each risk score. |

A repair replaces one whole function with the same signature and one return expression. The validator allows small integer calculations and a single comparison for risk. It bounds the expression size and checks the range of possible money amounts before replacement. The guest writes a temporary sibling and renames it, then updates the active function. This keeps a rejected edit from replacing the previous working version.

`Services.run_pytest()` runs three public examples in a disposable guest directory. The in-memory interpreter has no `/dev/null`, so pytest can log inside that directory. The SDK entry point continues to accept a test module on stdin. Public examples help diagnose a fault. They never supply a private grade.

## Verification

Prepare the [Python 3.13 image](../wlk/omni_bytes.md). Point `UNIFIED_OMNI_FIXTURES` to its directory and `WASMER_RL_WHEELS` to the verified wheel cache. Run `vendor/wasmer-next/lib/sdk/rl-python/images/prepare_bridge.py` with `chronolab` and then `testing` for any missing mounts. Run these checks from the repository root.

```sh
python3 -B benchmarks/wlk/chrono_services.py --test
python3 -B benchmarks/wlk/chrono_services.py
```

All nine combinations of service and incident template failed one expected public example. Each repaired child passed all three. The untouched parent kept the original files and behavior. Rewinding the child restored its original state, including the next two actions. Invalid syntax and an unknown path left the state unchanged.

In a separate check, two optimized guests processed 24 live actions each. Rereading and validating the files on every step took 21.37 ms at the median and 24.42 ms at p99. Keeping the installed functions took 20.65 ms and 22.84 ms. Final physical footprint and RSS were 470.91 and 543.53 MiB for reloads, then 471.91 and 544.53 MiB for reuse. Both complete sequences and final state hashes agreed. There were only 23 warm samples per process. No training, private evaluation, model inference for tool selection or public test time enters these measurements.

[Measured results](../../records/RL-12e/02-experiment-and-benchmark.json)
