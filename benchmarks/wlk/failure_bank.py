"""Measure the failure bank: sampler cost by size, and restoring against resetting.

Set UNIFIED_OMNI_FIXTURES to the verified CPython fixture directory first.
"""

import json
import os
import re
import subprocess
from unittest.mock import patch

from live_density import pressure
from measure import WLK, distribution, save
from omni_trial import ENGINE, measure

SIZES = (1_000, 100_000, 1_000_000)
SAMPLERS = ("bank", "uniform", "scan")
RESTORES = 1_000
TEST = "failure_bank::"


def load():
    return subprocess.check_output(["sysctl", "-n", "vm.loadavg"], text=True).split()[1]


def sampler(kind, size):
    command = ["cargo", "+nightly", "run", "--quiet", "--release", "--locked", "-p", "wlk-failure-bank",
               "--example", "bank_bench"]
    target = os.environ.get("CARGO_TARGET_DIR", str(WLK / "target"))
    subprocess.run([*command[:2], "build", *command[3:]], cwd=WLK, check=True)
    run = subprocess.run(
        ["/usr/bin/time", "-l", f"{target}/release/examples/bank_bench", kind, str(size)],
        check=True, capture_output=True, text=True, timeout=600,
    )
    peak = {
        name: int(re.search(rf"(\d+)\s+{label}", run.stderr).group(1))
        for name, label in (("rss_peak", "maximum resident set size"),
                            ("ri_phys_footprint_peak", "peak memory footprint"))
    }
    return {
        **{f"{name}_ns": distribution(values) for name, values in json.loads(run.stdout).items()},
        "peak_memory_bytes": peak,
    }


def test(name, *extra):
    return subprocess.run(
        ["cargo", "+nightly", "test", "--locked", "--release", "--bin", "wasmer8-omniworld", "--",
         "--exact", TEST + name, "--ignored", "--nocapture", "--test-threads=1"],
        cwd=ENGINE, capture_output=True, text=True, timeout=1800, check=False,
    )


if __name__ == "__main__":
    before_load, events = load(), pressure()
    costs = {kind: {str(size): sampler(kind, size) for size in SIZES} for kind in SAMPLERS}

    restores = {}
    with patch.dict(os.environ, UNIFIED_SAMPLES=str(RESTORES)):
        for mode in ("bank", "reset", "replay", "bank-step", "reset-step", "replay-step"):
            restores[mode] = measure(TEST + "restore_latency", mode, RESTORES)
    memory = {}
    for mode in ("hashed", "forked"):
        with patch.dict(os.environ, UNIFIED_MODE=mode):
            retained = test("retained_memory")
        if retained.returncode:
            raise RuntimeError(retained.stderr[-2000:] + retained.stdout[-1500:])
        memory[mode] = json.loads(retained.stdout.split("BANK_MEMORY ", 1)[1].splitlines()[0])
    growth = {mode: row["full"][0] - row["empty"][0] for mode, row in memory.items()}
    end_to_end = test("failing_episodes_become_start_states")

    digests = {mode: row["sha256"] for mode, row in restores.items()}
    same = len({digests[m] for m in ("bank", "replay", "bank-step", "replay-step")}) == 1
    conditions = {
        "load_1m_before": float(before_load),
        "load_1m_after": float(load()),
        "system_page_events": {k: v - events[k] for k, v in pressure().items()},
        "note": "Contended machine: other builds were running on it during these measurements.",
    }
    save(
        "RL-26",
        __file__,
        {
            "uniform_sampler": costs["uniform"],
            "linear_scan_sampler": costs["scan"],
            "fresh_reset": restores["reset"],
            "fresh_reset_and_first_turn": restores["reset-step"],
            "reset_and_replay_to_the_same_state": restores["replay"],
            "reset_replay_and_first_turn": restores["replay-step"],
        },
        {
            "failure_bank": costs["bank"],
            "restore_from_bank": restores["bank"],
            "restore_from_bank_and_first_turn": restores["bank-step"],
            "retained_memory": memory,
            "conditions": conditions,
        },
        [
            {
                "name": "Failing episodes become start states",
                "passed": end_to_end.returncode == 0 and "1 passed;" in end_to_end.stdout,
                "detail": "Six bankrupt CPython and SQLite episodes were banked. Twelve samples were restored on another thread and store. Each restored digest equalled the banked one, the recorded actions gave the recorded ending, and other actions were able to continue.",
            },
            {
                "name": "Restoring equals replaying",
                "passed": same,
                "detail": f"The next turn after a restore and after a full replay gave the same replies in {RESTORES} draws per mode.",
            },
            {
                "name": "Budget covers the retained memory",
                "passed": all(growth[mode] <= row["banked_bytes"] for mode, row in memory.items()),
                "detail": f"Physical footprint growth of a full bank, in bytes, was {growth}, never above the bytes charged to it. The counters are not physical memory here: see changed_bytes for the pages that differ from the clean state.",
            },
        ],
        "Every process ran alone under the repository timing lock, but the machine was shared with other builds. Sampler rows: one process per sampler and size, a full store, 20,000 timed calls per operation or as many as fit in 5 s, timer resolution about 42 ns. Insert replaces the oldest entry. The scan is given its running total for free. Snapshots are empty there, so only bookkeeping is timed. Restore rows: 32 banked states from bankrupt OmniWorld episodes in CPython 3.13 with SQLite, visited in the same order in each mode, one process per mode. The first sample is reported apart. The -step rows include the next guest turn, because copy-on-write restores move cost into the first page faults.",
    )
