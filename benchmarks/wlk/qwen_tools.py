"""Serial and grouped CPU generation with independent random streams per call."""

import hashlib
import json
import subprocess
import sys
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary
from python_world import footprint

GROUP = 8
ROUNDS = 25
SEED = 17
TEMPERATURE = 1.6


def child(grouped):
    pages = pressure()
    start = footprint()
    begin = perf_counter_ns()
    sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
    import torch
    from qwen_policy import Policy, calls, patches, queries

    policy = Policy(SEED, TEMPERATURE)
    setup = perf_counter_ns() - begin
    digest = hashlib.sha256()
    times, logps = [], []
    tokens = 0
    layouts = ("store", "wholesale", "depot")
    for group in range(ROUNDS):
        layout = layouts[group % len(layouts)]
        prompt, legal = (
            (f"Check {layout} invoice totals by turn 3.", queries(layout)),
            ("Reconcile orders and protect forecasts.", calls("settle", "reconcile", "filter", "observe")),
            ("Repair invoices, prices and risk checks.", patches()),
            ("Finish repairs.", calls("retrain", "filter") + ("<submit/>",) + patches()),
        )[group % 4]
        # Shared first turns. Later turns contain independent public observations.
        requests = [
            (prompt if group % 4 == 0 else f"Equity {110000 + i + group}. {prompt}", legal)
            for i in range(GROUP)
        ]
        rngs = [torch.Generator().manual_seed(SEED + group * GROUP + i) for i in range(GROUP)]
        now = perf_counter_ns()
        if grouped:
            results = policy.sample(requests, rngs)
        else:
            results = [
                policy.sample([request], [rng])[0] for request, rng in zip(requests, rngs, strict=True)
            ]
        times.append(perf_counter_ns() - now)
        for result in results:
            if result.text not in legal or policy.tokenizer.decode(result.tokens) != result.text:
                raise ValueError(result)
            digest.update(json.dumps([result.text, result.tokens]).encode())
            logps.extend(c.logp for c in result.choices)
            tokens += len(result.tokens)
    print(
        json.dumps(
            {
                "start": start,
                "live": footprint(),
                "cold": times[0],
                "warm": times[1:],
                "setup_ns": setup,
                "elapsed_ns": sum(times[1:]),
                "sha256": digest.hexdigest(),
                "logps": logps,
                "tokens": tokens,
                "threads": torch.get_num_threads(),
                "system_page_events": {k: v - pages[k] for k, v in pressure().items()},
            }
        )
    )


def run(mode):
    row = json.loads(subprocess.check_output([sys.executable, "-B", __file__, mode], text=True, timeout=600))
    logps = row["logps"]
    if min(*row["start"], *row["live"]) <= 0 or len(row["warm"]) != ROUNDS - 1:
        raise RuntimeError("incomplete measurements")
    return dict(
        step_summary([row]),
        sha256=row["sha256"],
        decisions=len(logps),
        tokens=row["tokens"],
        threads=row["threads"],
        system_page_events=row["system_page_events"],
        warm_commands_per_second=round(GROUP * len(row["warm"]) * 1e9 / row["elapsed_ns"], 3),
    ), logps


if __name__ == "__main__":
    if len(sys.argv) > 1:
        child(sys.argv[1] == "batch")
    else:
        before, reference = run("serial")
        after, batched = run("batch")
        delta = max(abs(a - b) for a, b in zip(reference, batched, strict=True))
        save(
            "RL-12i",
            __file__,
            before,
            after,
            [
                {
                    "name": "Complete generated tokens",
                    "passed": before["sha256"] == after["sha256"] and before["tokens"] == after["tokens"],
                    "detail": f"Checked {ROUNDS * GROUP} sampled commands under the same model, temperature, stream seeds and public inputs.",
                },
                {
                    "name": "Legal action probabilities",
                    "passed": delta <= 2e-4 and len(reference) >= ROUNDS * GROUP,
                    "detail": f"Maximum absolute sampled log probability difference {delta:.8g} over {len(reference)} decisions.",
                },
            ],
            f"Fresh sequential CPU processes, temperature {TEMPERATURE}, first seed {SEED}. Each timed step produces {GROUP} complete constrained commands. SQL batches share a prompt. Other batches have distinct observations. Setup includes imports, weight digest, CPU loading and PEFT initialization. Excludes environment execution, grading and updates. Final physical footprint and RSS are process-local. Page counters are system-wide.",
            capability="RL-12",
        )
