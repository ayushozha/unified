"""AGT-17: cost of the side-effect ledger on the real exec_rpc host-call path.

Runs the same WASIX Python guest, which makes CALLS host calls per run, with no
ledger and with an EffectLedger at each durability, interleaved run by run.
Usage: python rpc_effect_overhead.py <python.webc> <work dir> [runs]
"""

import json
import os
import statistics
import sys
import time
from pathlib import Path

from wasmer_rl import EffectLedger, WorldConfig

CALLS = 32
CODE = f"""for i in range({CALLS}):
    external_lookup('send_email', i.to_bytes(4, 'little'))
result = b'done'
"""
MODES = ("none", "os", "full")


def pct(values, q):
    values = sorted(values)
    return values[min(len(values) - 1, int(q * len(values)))]


def main():
    package, work = Path(sys.argv[1]).read_bytes(), Path(sys.argv[2])
    runs = int(sys.argv[3]) if len(sys.argv) > 3 else 40
    work.mkdir(parents=True, exist_ok=True)
    tools = {"send_email": lambda request: b"queued"}
    samples = {mode: [] for mode in MODES}
    ledgers = {}
    for mode in MODES[1:]:
        path = work / f"rpc-{mode}.wlkl"
        path.unlink(missing_ok=True)
        ledgers[mode] = EffectLedger(path, agent="agent-0007", durability=mode)
    with WorldConfig(timeout_ms=120000).sandbox([package]) as guest:
        guest.exec_rpc(CODE, tools=tools, max_calls=CALLS)  # warm the compiled guest
        for run in range(runs):
            for mode in MODES:
                scope = None
                if mode != "none":
                    scope = ledgers[mode].scope(branch="main", first_turn=run * CALLS, irreversible={"send_email"})
                start = time.perf_counter_ns()
                report = guest.exec_rpc(CODE, tools=tools, max_calls=CALLS, effects=scope)
                samples[mode].append(time.perf_counter_ns() - start)
                if report["reason"] != "exited":
                    raise SystemExit(f"{mode}: {report['reason']}")
    for ledger in ledgers.values():
        ledger.flush()
    base = statistics.median(samples["none"])
    out = {"calls_per_run": CALLS, "runs": runs, "load_average": os.getloadavg()}
    for mode, values in samples.items():
        out[mode] = {
            "run_p50_ms": round(statistics.median(values) / 1e6, 3),
            "run_p95_ms": round(pct(values, 0.95) / 1e6, 3),
            "run_p99_ms": round(pct(values, 0.99) / 1e6, 3),
            "added_per_call_us": round((statistics.median(values) - base) / CALLS / 1e3, 1),
        }
    out["entries"] = {mode: ledger.size for mode, ledger in ledgers.items()}
    print(json.dumps(out))


if __name__ == "__main__":
    main()
