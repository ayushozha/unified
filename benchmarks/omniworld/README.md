# Wasmer 8 OmniWorld Benchmark Suite

One unified experiment on **Wasmer 8 (`wasmer-engine` commit `17118add9a` — PR `#196` Mach-O file-backed mapping patch)** proving something competitors struggle to deliver:

> **A sandboxed runtime that duplicates `32,768` complete live Python 3.13 + SQLite 3.53 worlds in one process (`141.5 ms`), explores deep alternative futures, rewinds live uncommitted SQLite + generator state in `31.6 µs`, and trains AI agents `3.18x` faster than `os.fork()` to `2.43x–4.26x` higher unseen-world profit.**

## Active turns and resident memory

Use [the verified workload](LiveLoad.md) for current latency and density checks. The original replay called a terminated environment after 23 turns. The archived 1,000-call timing cannot establish throughput for live turns.

## Quick Links

- **Plain-English Report:** [Wasmer-8-OmniWorld-Report.md](Wasmer-8-OmniWorld-Report.md)
- **Interactive HTML Dashboard:** [Wasmer-8-OmniWorld-Dashboard.html](Wasmer-8-OmniWorld-Dashboard.html)
- **Measured Wasmer 8 JSON Results:** [wasmer8_omniworld_results.json](results/wasmer8_omniworld_results.json)
- **Measured Competitor & Native Python JSON Results:** [competitors_omniworld_results.json](results/competitors_omniworld_results.json)

## Reproduce Everything

```bash
./run_all.sh
```

Runs all 4 unified Wasmer 8 stages (`engine/`) followed by the competitor failure/ceiling tests and Native Python `2 x 2` RL baselines (`competitors_bench.py`) on `omniworld_core.py`.
