"""Verify long fitted branches and measure clean and mutated rewinds with all descendants live."""

import json
import os
import subprocess

from live_density import binary, pressure
from measure import distribution, save, step_summary
from omni_trial import ENGINE

DEPTHS = [8, 12, 16]
COUNTS = [4, 8, 16]
ALLOWANCE = 1 << 30


def trial(executable, count=None):
    name = "recursive" if count is None else "measure_fitted"
    env = dict(os.environ)
    if count is not None:
        env.update(UNIFIED_FITTED_BRANCHES=str(count), UNIFIED_FITTED_BYTES=str(ALLOWANCE))
    start = pressure()
    run = subprocess.run(
        [
            executable,
            "--ignored",
            "--exact",
            "chronolab::branches::" + name,
            "--test-threads=1",
            "--nocapture",
        ],
        check=False,
        cwd=ENGINE,
        env=env,
        capture_output=True,
        text=True,
        timeout=900,
    )
    end = pressure()
    if run.returncode or "1 passed;" not in run.stdout:
        raise RuntimeError(run.stderr[-1400:] + run.stdout[-1200:])
    prefix = "NESTED " if count is None else "FITTED "
    data = [json.loads(line.split(prefix, 1)[1]) for line in run.stdout.splitlines() if prefix in line]
    vm = {k: end[k] - start[k] for k in start}
    if count is None:
        if [m["depth"] for m in data] != DEPTHS:
            raise ValueError("missing nesting result")
        for m in data:
            d = m["depth"]
            if (
                m["digests"] != data[-1]["digests"][: d + 1]
                or len(set(m["digests"])) != d + 1
                or m["restored"] != d
                or m["replayed"] != d
            ):
                raise ValueError("inconsistent parent state")
        return {"depths": data, "system_page_events": vm}
    (row,) = data
    pairs = [
        row[k]
        for k in ("start", "base", "standby", "verified", "active", "restored", "released", "reclaimed")
    ]
    clocks = [row[k] for k in ("fork_ns", "step_ns", "clean_ns", "dirty_ns")]
    if (
        row["n"] != count
        or row["reclaim_ns"] <= 0
        or row["parent_live"][0] != row["extensions"] + 1
        or row["distinct"] != count
        or row["extensions"] < 1
        or any(len(pair) != 2 or min(pair) <= 0 for pair in pairs)
        or any(len(clock) != count or min(clock) <= 0 for clock in clocks)
    ):
        raise ValueError("invalid or incomplete density measurement")
    row["system_page_events"] = vm
    return row


def summary(rows, mode):
    times = mode + "_ns"
    results = []
    for row in rows:
        samples = row[times]
        results.append(
            {
                "setup_ns": row["setup_ns"],
                "start": row["base"],
                "live": row["standby" if mode == "clean" else "active"],
                "cold": samples[0],
                "warm": samples[1:],
                "elapsed_ns": sum(samples[1:]),
            }
        )
    return dict(step_summary(results), sha256=rows[0]["base_sha256"])


if __name__ == "__main__":
    executable = binary()
    tree = trial(executable)
    widths = [trial(executable, n) for n in COUNTS]
    clean = summary(widths, "clean")
    dirty = summary(widths, "dirty")
    dirty["retained"] = widths
    dirty["nested"] = tree
    dirty["fork_ns"] = distribution(n for row in widths for n in row["fork_ns"])
    dirty["advance_ns"] = distribution(n for row in widths for n in row["step_ns"])
    save(
        "CHK-10a",
        __file__,
        clean,
        dirty,
        [
            {
                "name": "Every parent and its next continuation",
                "passed": tree["depths"][0]["digests"][0] == clean["sha256"],
                "detail": f"All {sum(DEPTHS)} parent digests and repeated updates matched at depths {DEPTHS}. Restored savepoints accepted rollback and the fitted state, rolling table, generator frame, RNG, six SQL tables and guest file agreed.",
            },
            {
                "name": "Independent updates and clean restores",
                "passed": all(row["base_sha256"] == clean["sha256"] for row in widths),
                "detail": f"Across {sum(COUNTS)} live children, validated every clean restore, checked every mutated child twice and restored every dirty child to the original digest.",
            },
        ],
        f"Compare parent live instances, object count and table charge after explicit cleanup at every depth and width. Record memory before and after reclaim. Use the stock ChronoLab image described in benchmarks/omniworld/ChronoLab.md. Run depth checks first and use a fresh native process for each width {COUNTS}. One thread owns each store. Compare raw restoring of fresh children with restoring those same children after a fitted 500-row update, new savepoint, charge and file write. Timers exclude verification, step work and initialization. First restore per mode and process reported separately. Report footprint and RSS before each set of restores and record remaining stages separately. System page events include other applications. Guard samples cap additional observed process growth at {ALLOWANCE} bytes. The sampled widths are not a saturation test or a tail guarantee.",
        capability="CHK-10",
    )
