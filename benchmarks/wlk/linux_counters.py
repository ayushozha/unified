"""Compare Linux per-mapping and aggregated worker accounting."""

import hashlib
import json
import re

from linux_guest import guest, test_executable
from measure import save, step_summary
from omni_trial import ENGINE

TEST = "process_memory::tests::measure_counters"


def run(exe, mode):
    if mode not in ("full", "rollup"):
        raise ValueError(mode)
    cmd = f"UNIFIED_COUNTER_MODE={mode} /probe --exact {TEST} --ignored --test-threads=1 --nocapture"
    output, host, events = guest(exe, cmd, markers=("COUNTER_START ", "COUNTER_LIVE "))
    [row] = re.findall(r"COUNTER_LIVE (.+)$", output, re.MULTILINE)
    setup, initial, live, sha = json.loads(row)
    samples = [
        v for line in re.findall(r"COUNTER_SAMPLES (.+)$", output, re.MULTILINE) for v in json.loads(line)
    ]
    if (
        "test result: ok. 1 passed" not in output
        or len(samples) != 1001
        or min(setup, *samples, *initial, *live) <= 0
    ):
        raise ValueError(output[-480:])
    return {
        "setup_ns": setup,
        "start": host["COUNTER_START "],
        "live": host["COUNTER_LIVE "],
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
        "events": events,
        "sha256": sha,
        "guest": {"start": initial, "live": live},
    }


def summary(rows):
    return {
        **step_summary(rows),
        "host_page_events": [r["events"] for r in rows],
        "guest_pss_rss_bytes": [r["guest"] for r in rows],
        "sha256": rows[0]["sha256"],
    }


def main():
    exe = test_executable(ENGINE, "wasmer8-omniworld", binary=True)
    before, after = [], []
    for mode in ("full", "rollup", "rollup", "full"):
        row = run(exe, mode)
        (before if mode == "full" else after).append(row)
        print(mode, row["guest"], row["events"], flush=True)
    data = bytearray([0x55]) * (8 * 1024 * 1024)
    for i in range(1001):
        data[i * 4096] = i % 256
    digest = hashlib.sha256(data).hexdigest()
    checks = [
        {
            "name": "Verified allocation",
            "passed": {r["sha256"] for r in before + after} == {digest},
            "detail": f"Independent SHA-256 after touching the same 8 MiB heap in every trial is {digest}.",
        },
        {
            "name": "Valid counters",
            "passed": all(
                0 < r["guest"]["live"][0] <= r["guest"]["live"][1] and min(*r["start"], *r["live"]) > 0
                for r in before + after
            ),
            "detail": "Require positive guest PSS and RSS in every sample and valid separate host readings.",
        },
    ]
    save(
        "ENG-13a",
        __file__,
        summary(before),
        summary(after),
        checks,
        "Earlier code linked only on Darwin. Compare Linux full smaps summation with smaps_rollup in the same release OmniWorld test binary. One fresh offline two-vCPU ARM Linux HVF guest per trial. Measure the read and parse of both counters, excluding setup, writes and validation. Full, rollup, rollup, full order. Host physical footprint and RSS include the entire VM. Guest PSS and RSS are separate. No model inference or Python execution in this counter test.",
        capability="ENG-13",
    )


if __name__ == "__main__":
    main()
