"""Compare fixed and stealable queues with real, store-local CPython episodes."""

import json
import os
import subprocess
from statistics import median

from live_density import binary, pressure
from measure import distribution, save
from omni_trial import ENGINE

EPISODES = 128
WORKERS = 8


def trial(exe, steal, skew):
    env = os.environ.copy()
    for key, enabled in (("UNIFIED_STEAL", steal), ("UNIFIED_SKEW", skew)):
        if enabled:
            env[key] = "1"
        else:
            env.pop(key, None)
    previous = pressure()
    run = subprocess.run(
        [exe, "--exact", "episodes::tests::workload::timed", "--ignored", "--test-threads=1", "--nocapture"],
        capture_output=True,
        env=env,
        cwd=ENGINE,
        timeout=900,
        text=True,
        check=False,
    )
    if run.returncode or "1 passed;" not in run.stdout or run.stdout.count("SCHEDULED ") != 1:
        raise RuntimeError(run.stderr[-2400:] + run.stdout[-500:])
    r = json.loads(run.stdout.split("SCHEDULED ", 1)[1].splitlines()[0])
    if (
        sum(r["counts"]) != EPISODES
        or len(r["counts"]) != WORKERS
        or len(r["samples"]) != WORKERS
        or any(len(r[k]) != EPISODES for k in ("queue", "service", "total"))
        or min(r["elapsed_ns"], *r["start"], *r["released"], *(x for s in r["samples"] for x in s)) <= 0
        or any(w + s != t or s <= 0 for w, s, t in zip(r["queue"], r["service"], r["total"], strict=True))
        or (not steal and r["stolen"])
    ):
        raise ValueError("incomplete or inconsistent episode work")
    r["system_page_events"] = {k: v - previous[k] for k, v in pressure().items()}
    return r


def summary(rows):
    out = {
        name + "_ns": distribution(t for row in rows for t in row[name])
        for name in ("queue", "service", "total")
    }
    out["verified_episodes_per_second"] = round(
        len(rows) * EPISODES * 1e9 / sum(r["elapsed_ns"] for r in rows), 2
    )
    out["sha256"] = sorted({r["sha256"] for r in rows})
    out["stolen"] = sum(r["stolen"] for r in rows)
    out["highest_sample_bytes"] = {
        key: median(max(p[i] for p in r["samples"]) for r in rows)
        for i, key in enumerate(("ri_phys_footprint", "rss"))
    }
    out["runs"] = [{k: v for k, v in r.items() if k not in ("queue", "service", "total")} for r in rows]
    return out


def main():
    exe = binary()
    before, after, checks = {}, {}, []
    for skew, label in ((False, "regular"), (True, "mixed")):
        control, candidate = [], []
        for steal in (False, True, True, False):
            (candidate if steal else control).append(trial(exe, steal, skew))
        old, new = summary(control), summary(candidate)
        before[label], after[label] = old, new
        checks.append(
            {
                "name": f"Ordered outputs, {label} horizons",
                "passed": len(old["sha256"]) == 1 and old["sha256"] == new["sha256"],
                "detail": f"Each run checks {EPISODES} ordered policy results for the same seeds. Compare the bit patterns for reward, equity and survival. SHA-256 {old['sha256']}.",
            }
        )
    checks.append(
        {
            "name": "Redistribution",
            "passed": after["mixed"]["stolen"] > 0,
            "detail": "At least one unstarted job changed worker in the deliberately skewed comparison.",
        }
    )
    save(
        "PAR-06",
        __file__,
        before,
        after,
        checks,
        "Two sets of four sequential macOS processes. Eight independent interpreter workers receive 16 seeds each at time zero. Fixed, stealing, stealing, fixed. The regular horizon is 40. The mixed run gives the first quarter of seeds 60 turns and the rest six. Both use mixed regime shifts and check alternatives on crises. Queue time includes worker setup from batch launch. Service includes environment boot and policy decisions. Total time measures completion from launch. Throughput includes joining workers and ordering outputs. Memory is sampled at eight fixed index completions. Values are not peaks. macOS compression can affect both readings.",
    )


if __name__ == "__main__":
    main()
