"""Matched CPU training and held-out evaluation, with actual guest work counted."""

import hashlib
import json
import random
import sys
from importlib.metadata import version
from pathlib import Path
from time import perf_counter_ns

import torch
from chronolab_scenarios import SIZES, TIERS, scenario
from chronolab_sources import sources
from chronolab_worker import IncidentWorker
from incident_grpo import BETA, CLIP, LEARNING_RATE, SEED, TEMPERATURE, Learner
from incident_rollout import GROUP, Attempt, Step, recover, request, rollout
from peft import get_peft_model_state_dict
from qwen_model import MODEL_SHA, digest
from qwen_policy import Policy
from safetensors.torch import load_file

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "wlk"))
from live_density import pressure
from python_world import footprint

UPDATES = 120
MODES = ("base", "flat", "replay", "tree", "recovery")
PERFECT = 2.0


def schedule(seed, updates):
    """Stratify the four tiers, balancing fork depths separately in each tier."""
    if type(updates) is not int or not 1 <= updates <= SIZES["train"]:
        raise ValueError("training count outside split")
    rng = random.Random(seed)
    decks = []
    for level in range(len(TIERS)):
        deck = list(range(level, SIZES["train"], len(TIERS)))
        rng.shuffle(deck)
        decks.append(deck)
    result = []
    for round_no in range(len(decks[0])):
        order = list(range(len(TIERS)))
        rng.shuffle(order)
        for level in order:
            result.append((decks[level][round_no], 1 + (round_no + level) % 3))
    return result[:updates]


def checksum(obj):
    return hashlib.sha256(json.dumps(obj, sort_keys=True, allow_nan=False).encode()).hexdigest()


def write_line(stream, row):
    print(json.dumps(row, allow_nan=False, separators=(",", ":")), file=stream, flush=True)


def terminal(steps, grade):
    if not steps or not steps[-1].reply["done"]:
        raise RuntimeError("missing terminal report")
    return {
        "commands": len(steps),
        "tokens": sum(len(s.command.tokens) for s in steps),
        "equity": steps[-1].reply["equity_cents"],
        "trace": checksum([[(s.command.text, s.reply) for s in steps], grade]),
        **grade,
    }


def group_record(lanes):
    episodes = [terminal(l.steps, l.grade) for l in lanes]
    # Repeated prefix tokens are context. They were generated only once.
    prefix = lanes[0].prefix
    shared = sum(len(s.command.tokens) for s in lanes[0].steps[:prefix])
    return {
        "prefix": prefix,
        "episodes": episodes,
        "tokens": sum(e["tokens"] for e in episodes) - (GROUP - 1) * shared,
    }


def collect(worker, policy, case, seed, mode, depth):
    if mode == "recovery":
        return recover(worker, policy, case, seed, fork=depth)
    if mode not in ("flat", "tree", "replay"):
        raise ValueError("unknown training mode")
    return Attempt(
        rollout(worker, policy, case, seed, fork=0 if mode == "flat" else depth, replay=mode == "replay")
    )


def train(worker, policy, mode, seed, updates, stream):
    learner = Learner(policy, updates)
    start = perf_counter_ns()
    counts = worker.stats()
    expected = counts["turns"]
    for index, (number, depth) in enumerate(schedule(seed, updates)):
        case = scenario("train", number)
        begin = perf_counter_ns()
        result = collect(worker, policy, case, seed + GROUP * index, mode, depth)
        sampled = perf_counter_ns()
        lanes = result.selected
        stats = learner.train_turn(lanes) if lanes[0].prefix else learner.train(lanes)
        end = perf_counter_ns()
        groups = [group_record(result.original)]
        if result.retry is not None:
            groups.append(group_record(result.retry))
        for attempt, g in enumerate(groups):
            expected += sum(e["commands"] - g["prefix"] for e in g["episodes"])
            if attempt == 0:
                expected += g["prefix"] * (GROUP if mode == "replay" else 1)
        counts = worker.stats()
        if counts["turns"] != expected or counts["saved"] != 0 or stats["update"] != index + 1:
            raise RuntimeError("unaccounted work, leaked handle or update mismatch")
        row = {
            "case": number,
            "tier": case.tier,
            "elapsed_ns": end - start,
            "sampling_ns": sampled - begin,
            "learning_ns": end - sampled,
            "step_ns": end - begin,
            "memory": footprint(),
            "worker": counts,
            "stats": stats,
            "groups": groups,
        }
        write_line(stream, row)
        if (index + 1) % 10 == 0 or index == 0:
            print(
                f"{mode} update={index + 1} commands={expected} seconds={(end - start) / 1e9:.1f}",
                file=sys.stderr,
                flush=True,
            )
    return counts["turns"]


@torch.no_grad()
def evaluate(worker, policy, stream, count):
    """Greedy, no resampling, no post-selection and no training grades in prompts."""
    if type(count) is not int or not 1 <= count <= SIZES["evaluation"]:
        raise ValueError("evaluation count outside split")
    initial = worker.stats()["turns"]
    calls = solves = 0
    begin = perf_counter_ns()
    for index in range(count):
        case = scenario("evaluation", index)
        files = sources(case)
        start = perf_counter_ns()
        worker.open(case)
        steps = []
        for _ in range(case.horizon):
            command = policy.sample([request(case.layout, case.horizon, files, steps)])[0]
            report = worker.turn(command.text)
            steps.append(Step(command, report))
            if report["done"]:
                break
        result = terminal(steps, worker.grade())
        solves += result["reward"] == PERFECT
        calls += len(steps)
        write_line(
            stream,
            {
                "case": index,
                "tier": case.tier,
                "layout": case.layout,
                "step_ns": perf_counter_ns() - start,
                **result,
            },
        )
        if (index + 1) % 25 == 0:
            print(f"evaluated={index + 1} solved={solves} calls={calls}", file=sys.stderr, flush=True)
    if worker.stats()["turns"] - initial != calls:
        raise RuntimeError("incorrect evaluation work count")
    return {"n": count, "solved": solves, "elapsed_ns": perf_counter_ns() - begin, "commands": calls}


def save_adapter(policy, directory):
    policy.net.save_pretrained(directory, safe_serialization=True, save_embedding_layers=False)
    path = directory / "adapter_model.safetensors"
    restored = load_file(path, device="cpu")
    expected = get_peft_model_state_dict(policy.net, save_embedding_layers=False)
    if (
        not restored
        or restored.keys() != expected.keys()
        or not all(torch.equal(restored[key], p) for key, p in expected.items())
    ):
        raise RuntimeError("saved adapter mismatch")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(mode, directory, *, seed=SEED, updates=UPDATES, evaluations=SIZES["evaluation"]):
    if mode not in MODES:
        raise ValueError("unknown run")
    directory.mkdir(parents=True, exist_ok=False)
    pages = pressure()
    start = footprint()
    begin = perf_counter_ns()
    policy = Policy(seed, TEMPERATURE)
    base = digest(policy.net, False)
    before = digest(policy.net, True)
    with IncidentWorker() as worker:
        setup = perf_counter_ns() - begin
        with (directory / "train.jsonl").open("x") as training:
            calls = train(worker, policy, mode, seed, updates, training) if mode != "base" else 0
        live = footprint()
        after = digest(policy.net, True)
        if mode != "base" and before == after:
            raise RuntimeError("unchanged LoRA adapter")
        adapter = save_adapter(policy, directory / "adapter") if mode != "base" else None
        with (directory / "evaluation.jsonl").open("x") as stream:
            evaluation = evaluate(worker, policy, stream, evaluations)
        if digest(policy.net, True) != after or digest(policy.net, False) != base:
            raise RuntimeError("weight drift")
        worker_end = worker.stats()
    summary = {
        "mode": mode,
        "seed": seed,
        "group": GROUP,
        "temperature": TEMPERATURE,
        "updates": updates if mode != "base" else 0,
        "calls": calls,
        "evaluation": evaluation,
        "learning_rate": LEARNING_RATE,
        "clip": CLIP,
        "beta": BETA,
        "threads": torch.get_num_threads(),
        "start": start,
        "live": live,
        "setup_ns": setup,
        "worker_end": worker_end,
        "total_ns": perf_counter_ns() - begin,
        "model_sha256": MODEL_SHA,
        "base": base,
        "adapter_before": before,
        "adapter_after": after,
        "adapter_file": adapter,
        "packages": {name: version(name) for name in ("torch", "peft", "transformers", "safetensors")},
        "system_page_events": {k: v - pages[k] for k, v in pressure().items()},
    }
    with (directory / "result.json").open("x") as stream:
        write_line(stream, summary)
    return summary


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=MODES)
    parser.add_argument("directory", type=Path, help="A new directory for the private logs and adapter")
    options = parser.parse_args()
    result = run(options.mode, options.directory)
    print(json.dumps(result, allow_nan=False))
