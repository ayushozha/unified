"""Run and audit a full controlled series. Keep weights and raw event logs private."""

import argparse
import csv
import hashlib
import json
import math
import subprocess
import sys
from pathlib import Path
from statistics import fmean

from measure import ROOT, save, step_summary

OMNI = ROOT / "benchmarks/omniworld"
sys.path.insert(0, str(OMNI))

from chronolab_scenarios import SIZES, TIERS, scenario
from incident_training import GROUP, MODES, PERFECT, SEED, UPDATES, checksum, schedule

OUTPUT = ROOT / "records/RL-12k"


def rows(file):
    return [json.loads(line) for line in file.read_text().splitlines()]


def table(path, items):
    with path.open("w", newline="") as file:
        writer = csv.DictWriter(file, fieldnames=list(items[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(items)


def compare(initial, trained):
    """Exact two-sided paired test on discordant perfect scores."""
    a = {r["case"]: r for r in initial}
    b = {r["case"]: r for r in trained}
    if set(a) != set(b) or len(a) != len(initial) or len(b) != len(trained) or not a:
        raise ValueError("unpaired holdout")
    wins = sum(a[i]["reward"] < PERFECT == b[i]["reward"] for i in a)
    losses = sum(b[i]["reward"] < PERFECT == a[i]["reward"] for i in a)
    total = wins + losses
    prob = min(1.0, 2 * sum(math.comb(total, k) for k in range(min(wins, losses) + 1)) / 2**total)
    return {
        "new_solves": wins,
        "lost_solves": losses,
        "p_two_sided": prob,
        "paired_mean_equity_delta_cents": round(fmean(b[i]["equity"] - a[i]["equity"] for i in a), 3),
    }


def evaluation(results):
    def summary(items):
        return {
            "solved": sum(r["reward"] == PERFECT for r in items),
            "n": len(items),
            "mean_reward": round(fmean(r["reward"] for r in items), 4),
            "mean_equity_cents": round(fmean(r["equity"] for r in items), 2),
        }

    return dict(
        summary(results), by_tier={tier: summary([r for r in results if r["tier"] == tier]) for tier in TIERS}
    )


def generated_tokens(groups):
    """An attempt logs its common trunk once. A retry restores that trunk from the first attempt."""
    total = groups[0]["tokens"]
    for retry in groups[1:]:
        repeated = sum(e["tokens"] for e in retry["episodes"]) - retry["tokens"]
        shared, remainder = divmod(repeated, GROUP - 1)
        if remainder or shared < 0 or bool(shared) != bool(retry["prefix"]) or shared > retry["tokens"]:
            raise ValueError("invalid retry token accounting")
        total += retry["tokens"] - shared
    return total


def curve(mode, records):
    points = []
    previous = 0
    plan = schedule(SEED, UPDATES)
    if len(records) != len(plan):
        raise ValueError("incomplete updates")
    hashes = []
    for update, (row, (case, depth)) in enumerate(zip(records, plan, strict=True), 1):
        groups = row["groups"]
        stats = row["stats"]
        if (
            row["case"] != case
            or stats["update"] != update
            or row["tier"] != scenario("train", case).tier
            or len(groups) not in ((1, 2) if mode == "recovery" else (1,))
            or groups[0]["prefix"] != (0 if mode == "flat" else depth)
            or row["worker"]["saved"]
            or stats["max_logp_error"] > 2e-4
        ):
            raise ValueError("unverified training group")
        work = 0
        for k, group in enumerate(groups):
            if len(group["episodes"]) != GROUP:
                raise ValueError("incorrect group size")
            work += sum(e["commands"] - group["prefix"] for e in group["episodes"])
            if not k:
                work += group["prefix"] * (GROUP if mode == "replay" else 1)
        calls = row["worker"]["turns"]
        if calls != previous + work:
            raise ValueError("omitted tool calls")
        previous = calls
        hashes.append(checksum(groups))
        first = groups[0]["episodes"]
        chosen = groups[-1]["episodes"]
        full = [e for g in groups for e in g["episodes"]]
        points.append(
            {
                "mode": mode,
                "update": update,
                "case": case,
                "tier": row["tier"],
                "depth": groups[-1]["prefix"],
                "elapsed_s": round(row["elapsed_ns"] / 1e9, 6),
                "calls": calls,
                "generated_tokens": generated_tokens(groups),
                "episodes": len(full),
                "original_reward": fmean(e["reward"] for e in first),
                "update_reward": fmean(e["reward"] for e in chosen),
                "all_reward": fmean(e["reward"] for e in full),
                "pass_rate": fmean(e["reward"] == PERFECT for e in chosen),
                "retry": int(len(groups) > 1),
                "zero_credit": int(stats["zero_advantage"]),
                "loss": stats["loss"],
                "kl": stats["kl"],
                "gradient": stats["gradient"],
                "decisions": stats["decisions"],
                "rollout_s": round(row["sampling_ns"] / 1e9, 6),
                "learning_s": round(row["learning_ns"] / 1e9, 6),
                "trainer_physical": row["memory"][0],
                "trainer_rss": row["memory"][1],
                "worker_physical": row["worker"]["memory"][0],
                "worker_rss": row["worker"]["memory"][1],
                "trace": hashes[-1],
            }
        )
    return points, checksum(hashes)


def metrics(folder, mode):
    path = folder / mode
    result = json.loads((path / "result.json").read_text())
    held = rows(path / "evaluation.jsonl")
    records = rows(path / "train.jsonl")
    if (
        result["mode"] != mode
        or result["seed"] != SEED
        or result["group"] != GROUP
        or [r["case"] for r in held] != list(range(SIZES["evaluation"]))
        or any(
            r["tier"] != scenario("evaluation", i).tier or r["layout"] != scenario("evaluation", i).layout
            for i, r in enumerate(held)
        )
    ):
        raise ValueError("mixed runs or cases")
    observed = evaluation(held)
    if (
        result["evaluation"]["solved"] != observed["solved"]
        or result["evaluation"]["n"] != observed["n"]
        or result["evaluation"]["commands"] != sum(e["commands"] for e in held)
        or result["worker_end"]["saved"]
        or result["calls"] + sum(e["commands"] for e in held) != result["worker_end"]["turns"]
    ):
        raise ValueError("incomplete evaluation")
    result["held_out"] = observed
    if mode == "base":
        if records or result["adapter_before"] != result["adapter_after"]:
            raise ValueError("unexpected training")
        return result, [], held
    points, trace = curve(mode, records)
    if (
        result["adapter_before"] == result["adapter_after"]
        or result["updates"] != len(points)
        or result["calls"] != points[-1]["calls"]
        or not result["adapter_file"]
    ):
        raise ValueError("invalid learned weights or calls")
    with (path / "adapter" / "adapter_model.safetensors").open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != result["adapter_file"]:
            raise ValueError("adapter checksum mismatch")
    warm = [r["step_ns"] for r in records[1:]]
    durations = step_summary(
        [
            {
                "start": result["start"],
                "live": result["live"],
                "setup_ns": result["setup_ns"],
                "cold": records[0]["step_ns"],
                "warm": warm,
                "elapsed_ns": sum(warm),
            }
        ]
    )
    result.update(durations)
    result.update(
        training_trace=trace,
        train_seconds=points[-1]["elapsed_s"],
        optimizer_seconds=round(sum(p["learning_s"] for p in points), 3),
        rollout_seconds=round(sum(p["rollout_s"] for p in points), 3),
        episodes=sum(p["episodes"] for p in points),
        retries=sum(p["retry"] for p in points),
        recovered=sum(bool(p["retry"]) and not p["zero_credit"] for p in points),
        zero_credit=sum(p["zero_credit"] for p in points),
        first_20_reward=round(fmean(p["update_reward"] for p in points[:20]), 4),
        last_20_reward=round(fmean(p["update_reward"] for p in points[-20:]), 4),
        maximum_sampled_bytes={
            k: max(p[k] for p in points)
            for k in ("trainer_physical", "trainer_rss", "worker_physical", "worker_rss")
        },
    )
    return result, points, held


def collect(folder):
    results, learning, held = {}, [], {}
    for mode in MODES:
        results[mode], points, held[mode] = metrics(folder, mode)
        learning.extend(points)
    baseline = results["flat"]
    candidate = results["tree"]
    replay = results["replay"]
    checks = [
        {
            "name": "Aligned starting state",
            "passed": all(
                len({json.dumps(m[key], sort_keys=True) for m in results.values()}) == 1
                for key in (
                    "base",
                    "adapter_before",
                    "packages",
                    "model_sha256",
                    "threads",
                    "temperature",
                    "seed",
                    "beta",
                    "clip",
                    "learning_rate",
                )
            ),
            "detail": "Check the actual frozen parameter digest, initial adapter, model file, seed, settings, CPU threads and dependencies.",
        },
        {
            "name": "Matched shared-state and replay training",
            "passed": candidate["training_trace"] == replay["training_trace"]
            and candidate["adapter_after"] == replay["adapter_after"]
            and [r["trace"] for r in held["replay"]] == [r["trace"] for r in held["tree"]],
            "detail": "Compare all training trajectories, terminal grades, final learned weights and held-out greedy actions.",
        },
        {
            "name": "Work accounting",
            "passed": replay["calls"] - candidate["calls"]
            == sum((GROUP - 1) * depth for _, depth in schedule(SEED, UPDATES)),
            "detail": "All sampled commands, discarded attempts and prefix replays are included.",
        },
        {
            "name": "Complete holdout",
            "passed": all(r["held_out"]["n"] == SIZES["evaluation"] for r in results.values()),
            "detail": "Each final model performed one greedy evaluation on each held-out case. Functional verification has no minimum learning gain.",
        },
    ]
    table(OUTPUT / "learning.csv", learning)
    table(
        OUTPUT / "evaluation.csv",
        [{"mode": mode, **row} for mode, records in held.items() for row in records],
    )
    for mode in MODES[1:]:
        results[mode]["versus_base"] = compare(held["base"], held[mode])
        if mode != "flat":
            results[mode]["versus_flat"] = compare(held["flat"], held[mode])
    candidate["controls"] = {k: results[k] for k in ("base", "replay", "recovery")}
    save(
        "RL-12k",
        __file__,
        baseline,
        candidate,
        checks,
        "Fresh CPU processes. Flat credit covers the complete independent trajectory. Replay and shared modes assign credit at the fork. Recovery keeps two older states and retries at most once if all grades agree below full reward. A retry at the opening uses flat credit. Timing includes command generation, every branch, grading and optimization. Setup excludes module imports. Final trainer footprint and RSS precede evaluation. Worker samples and system-wide memory pressure are separate. CSV files include every update and held-out case. One fixed seed. Paired two-sided exact tests concern the fixed adapters on these synthetic cases, with no adjustment for multiple comparisons. PASS certifies execution, not quality improvement.",
        capability=["RL-12", "RL-13", "RL-21", "RL-22"],
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "folder", nargs="?", type=Path, default=Path.home() / ".cache" / "unified" / "incident-runs"
    )
    parser.add_argument("--collect-only", action="store_true")
    options = parser.parse_args()
    if not options.collect_only:
        for mode in MODES:
            subprocess.run(
                [sys.executable, "-Bu", str(OMNI / "incident_training.py"), mode, str(options.folder / mode)],
                check=True,
            )
    collect(options.folder)
