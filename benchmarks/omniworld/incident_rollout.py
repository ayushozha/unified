"""Trusted rollout code. Only public text and a grammar reach the language policy."""

from dataclasses import dataclass, field

import torch
from chronolab_ledger import ORDER_LAYOUTS
from chronolab_sources import sources
from qwen_policy import Command, calls, patches, queries

GROUP = 8
HISTORY = 2
RECOVERY_STREAM = 1 << 61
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
    prefix: int = 0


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


def branch(worker, policy, public, seed, fork, replay, history=None):
    """Keep the first execution in replay mode. Recreate it for the other seven lanes."""
    steps = []
    stream = torch.Generator().manual_seed(seed ^ (1 << 62))
    for depth in range(fork):
        if history is not None:
            slot = GROUP + 1 + depth % HISTORY
            worker.save(slot)
            history[slot] = depth
        command = policy.sample([request(*public, steps)], [stream])[0]
        reply = worker.turn(command.text)
        if reply["done"]:
            raise RuntimeError("terminal branch point")
        steps.append(Step(command, reply))
    if replay:
        worker.save(1)
        for slot in range(2, GROUP + 1):
            worker.restore(0)
            for step in steps:
                if worker.turn(step.command.text) != step.reply:
                    raise RuntimeError("replayed prefix diverged")
            worker.save(slot)
    elif steps:
        worker.save(0)
    return steps


def rollout(worker, policy, case, seed, *, serial=False, fork=0, replay=False):
    """Fork after zero to three commands. Submission first becomes legal on turn four."""
    if type(fork) is not int or not 0 <= fork < min(4, case.horizon) or (replay and not fork):
        raise ValueError("invalid branch point")
    if worker.slots < GROUP + 1:
        raise ValueError("insufficient checkpoints")
    public = opening(worker, case)
    prefix = branch(worker, policy, public, seed, fork, replay)
    return continuations(worker, policy, public, seed, prefix, serial=serial, replay=replay)


def continuations(worker, policy, public, seed, prefix, *, serial=False, replay=False):
    fork = len(prefix)
    lanes = [Lane(steps=prefix.copy(), prefix=fork) for _ in range(GROUP)]
    streams = [torch.Generator().manual_seed(seed + i) for i in range(GROUP)]
    _, horizon, _ = public
    for _ in range(fork, horizon):
        active = [i for i, lane in enumerate(lanes) if lane.grade is None]
        if not active:
            break
        requests = [request(*public, lanes[i].steps) for i in active]
        commands = generate(policy, requests, [streams[i] for i in active], serial)
        for i, command in zip(active, commands, strict=True):
            lane = lanes[i]
            slot = i + 1
            saved = replay or len(lane.steps) > fork
            worker.restore(slot if saved else 0)
            report = worker.turn(command.text)
            lane.steps.append(Step(command, report))
            if report["done"]:
                lane.grade = worker.grade()
                if saved:
                    worker.release(slot)
            else:
                worker.save(slot)
    worker.release(0)
    if any(lane.grade is None for lane in lanes):
        raise RuntimeError("incomplete group")
    return lanes


@dataclass(frozen=True, slots=True)
class Attempt:
    original: list[Lane]
    retry: list[Lane] | None = None

    @property
    def selected(self):
        """A retry always replaces the failed group, even if its mean score falls."""
        return self.original if self.retry is None else self.retry


def needs_retry(lanes):
    if len(lanes) != GROUP or any(lane.grade is None for lane in lanes):
        raise ValueError("incomplete group")
    grades = [lane.grade["reward"] for lane in lanes]
    if any(not 0 <= reward <= 2 for reward in grades):
        raise ValueError("invalid terminal grade")
    return min(grades) == max(grades) < 2


def recover(worker, policy, case, seed, *, fork):
    """Retain two trunk states and retry a constant failed group once."""
    if type(fork) is not int or not 1 <= fork < min(4, case.horizon):
        raise ValueError("invalid recovery depth")
    if worker.slots < GROUP + 1 + HISTORY:
        raise ValueError("worker needs two recovery slots")
    public = opening(worker, case)
    history = {}
    try:
        prefix = branch(worker, policy, public, seed, fork, False, history)
        original = continuations(worker, policy, public, seed, prefix)
        if needs_retry(original):
            for slot, depth in sorted(history.items(), key=lambda item: item[1], reverse=True):
                if all(step.reply["ok"] for step in prefix[:depth]):
                    worker.restore(slot)
                    worker.save(0)
                    retry = continuations(worker, policy, public, seed ^ RECOVERY_STREAM, prefix[:depth])
                    return Attempt(original, retry)
        return Attempt(original)
    finally:
        for slot in history:
            if worker.child.poll() is None:
                worker.release(slot)
