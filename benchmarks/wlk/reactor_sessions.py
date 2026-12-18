"""Compare per-turn snapshots to a shared boot image and save on displacement."""

import hashlib
import json
import os
from pathlib import Path

from measure import save, step_summary, trial

ORDERS = ((False, True), (True, False)) * 2


def run(lazy):
    r = trial(
        "wasmer-world", "measure_reactor_sessions", integration="measure", REACTOR_LAZY="1" if lazy else None
    )
    if r["lazy"] != lazy or len(r["warm"]) != 512 or min(*r["start"], *r["live"], *r["warm"]) <= 0:
        raise ValueError("incomplete trial")
    return r


def digest():
    h = hashlib.sha256()
    for session in range(513):
        total = 0
        for step in range(10):
            total += (session + step) % 32 + 1
            h.update(total.to_bytes(4, "little"))
    return list(h.digest())


if __name__ == "__main__":
    raw = [run(mode) for order in ORDERS for mode in order]
    if path := os.getenv("UNIFIED_RAW"):
        Path(path).write_text(json.dumps(raw, indent=2) + "\n")
    expected = digest()
    results = []
    for lazy in (False, True):
        group = [r for r in raw if r["lazy"] == lazy]
        summary = step_summary(group)
        summary["sha256"] = sorted({bytes(r["sha256"]).hex() for r in group})
        results.append(summary)
    save(
        "INT-02d",
        __file__,
        *results,
        [
            {
                "name": "Every partial sum agrees with an independent implementation",
                "passed": all(r["sha256"] == expected for r in raw),
                "detail": f"Verified 41,040 turns including every reset. SHA256 per trial {bytes(expected).hex()}.",
            }
        ],
        "Four fresh release processes per mode in alternating order. Measure one session of ten stateful turns including creation and close. "
        "The original world commits a snapshot on every typed step. The reactor copies the request and response, runs the same Wasm step and saves only displaced sessions. "
        "Both have a one second deadline per call, equal fuel and three private pages. First use and setup are separate. Throughput includes hashing. "
        "Measure physical footprint and RSS before setup and after the final session. No compression or peak tracking.",
        capability=["INT-02", "RT-01"],
    )
