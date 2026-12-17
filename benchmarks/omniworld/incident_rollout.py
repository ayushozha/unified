"""Trusted rollout code. Only public text and a grammar reach the language policy."""

from dataclasses import dataclass, field

import torch
from chronolab_ledger import ORDER_LAYOUTS
from chronolab_sources import sources
from qwen_policy import Command, calls, patches, queries

GROUP = 8
LEDGER = calls("reconcile", "settle", "filter", "retrain")
REPAIR = patches() + calls("filter", "retrain", "accept_all", "tighten", "relax") + ("<pytest/>", "<submit/>")


@dataclass(frozen=True, slots=True)
class Step:
    command: Command
    reply: dict


@dataclass(slots=True)
class Lane:
    steps: list[Step] = field(default_factory=list)
    grade: dict | None = None


def request(layout, horizon, files, steps):
    """Derive the next prompt from installed code and past public responses only."""
    turn = len(steps) + 1
    if turn > horizon or (steps and steps[-1].reply["done"]):
        raise ValueError("episode ended")
    if turn == 1:
        columns = ", ".join(ORDER_LAYOUTS[layout])
        return f"Inspect orders({columns}) before settlement.", queries(layout)
    last = steps[-1].reply
    actions = []
    for step in steps:
        text = step.command.text
        if text.startswith("<python>"):
            actions.append(
                text.removeprefix("<python>").removesuffix("</python>")
                + ("" if step.reply["ok"] else " failed")
            )
    earlier = ", ".join(actions) or "none"
    prompt = f"Turn {turn}/{horizon}. Equity {last['equity_cents']}. Actions: {earlier}."
    if turn <= 3:
        sql = steps[0]
        result = sql.reply["result"]["rows"] if sql.reply["ok"] else sql.reply["error"]
        return (
            f"Settle correct invoices by turn 3. {prompt} {sql.command.text} gave {result}.",
            LEDGER,
        )
    current = files.copy()
    for step in steps:
        if step.command.text.startswith("<patch ") and step.reply["ok"]:
            current[step.reply["result"]] = step.command.text.split(">", 1)[1].removesuffix("</patch>")
    code = " ".join(source.split("return ", 1)[-1].strip() + "." for source in current.values())
    return (
        f"Repair sales and fraud detection. {prompt} Invoice, price and risk: {code} Last result: {last['result']}.",
        REPAIR,
    )


def opening(worker, case):
    opened = worker.open(case)
    if opened != {"horizon": case.horizon, "columns": list(ORDER_LAYOUTS[case.layout])}:
        raise RuntimeError("inconsistent guest schema")
    worker.save(0)
    return case.layout, opened["horizon"], sources(case)


def generate(policy, requests, rngs, serial):
    if serial:
        return [
            policy.sample([prompt], None if rngs is None else [rngs[i]])[0]
            for i, prompt in enumerate(requests)
        ]
    return policy.sample(requests, rngs)


def rollout(worker, policy, case, seed, *, serial=False):
    """Run eight complete, independently sampled episodes from the same opening."""
    if worker.slots < GROUP + 1:
        raise ValueError("insufficient checkpoints")
    public = opening(worker, case)
    lanes = [Lane() for _ in range(GROUP)]
    streams = [torch.Generator().manual_seed(seed + i) for i in range(GROUP)]
    for _ in range(case.horizon):
        active = [i for i, lane in enumerate(lanes) if lane.grade is None]
        if not active:
            break
        requests = [request(*public, lanes[i].steps) for i in active]
        commands = generate(policy, requests, [streams[i] for i in active], serial)
        for i, command in zip(active, commands, strict=True):
            lane = lanes[i]
            slot = i + 1
            worker.restore(slot if lane.steps else 0)
            report = worker.turn(command.text)
            lane.steps.append(Step(command, report))
            if report["done"]:
                lane.grade = worker.grade()
                if len(lane.steps) > 1:
                    worker.release(slot)
            else:
                worker.save(slot)
    worker.release(0)
    if any(lane.grade is None for lane in lanes):
        raise RuntimeError("incomplete group")
    return lanes
