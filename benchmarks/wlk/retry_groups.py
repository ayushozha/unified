"""Controlled identical failures and a single, fully counted CPU retry per case."""

import hashlib
import json
import subprocess
import sys
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary
from python_world import footprint

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker
from incident_grpo import SEED, TEMPERATURE
from incident_rollout import (
    GROUP,
    RECOVERY_STREAM,
    Attempt,
    continuations,
    needs_retry,
    opening,
    recover,
    rollout,
)
from qwen_policy import Policy, calls

CASES = (3, 7, 11, 15)


class ForcedFailure:
    """Inject the same failed first attempt only. Recovery samples from the real policy."""

    def __init__(self, policy):
        self.policy = policy
        self.calls = 0

    def sample(self, requests, streams):
        self.calls += 1
        if self.calls > 4:
            return self.policy.sample(requests, streams)
        command = (requests[0][1][0], *calls("settle", "retrain"), "<submit/>")[self.calls - 1]
        if not all(command in legal for _, legal in requests):
            raise RuntimeError("invalid fixture")
        return self.policy.sample([(prompt, (command,)) for prompt, _ in requests], streams)


def replay(worker, policy, case, seed):
    original = rollout(worker, policy, case, seed, fork=3)
    if not needs_retry(original):
        raise RuntimeError("injection did not reproduce")
    public = opening(worker, case)
    prefix = original[0].steps[:1]
    if worker.turn(prefix[0].command.text) != prefix[0].reply:
        raise RuntimeError("mismatched replay")
    worker.save(0)
    return Attempt(original, continuations(worker, policy, public, seed ^ RECOVERY_STREAM, prefix))


def child(shared):
    pages = pressure()
    start = footprint()
    begin = perf_counter_ns()
    policy = Policy(SEED, TEMPERATURE)
    digest = hashlib.sha256()
    elapsed = []
    cases = []
    with IncidentWorker() as worker:
        setup = perf_counter_ns() - begin
        for index in CASES:
            seed = SEED + index * GROUP
            case = scenario("train", index)
            t = perf_counter_ns()
            model = ForcedFailure(policy)
            attempt = (
                recover(worker, model, case, seed, fork=3) if shared else replay(worker, model, case, seed)
            )
            elapsed.append(perf_counter_ns() - t)
            if not needs_retry(attempt.original) or attempt.retry is None:
                raise ValueError("no retry")
            stats = worker.stats()
            if stats["saved"]:
                raise RuntimeError("leaked handles")
            for group in (attempt.original, attempt.retry):
                for lane in group:
                    trace = [(step.command.text, step.reply) for step in lane.steps]
                    digest.update(json.dumps([trace, lane.grade], sort_keys=True).encode())
            row = {
                "case": index,
                "first": [l.grade["reward"] for l in attempt.original],
                "retry": [l.grade["reward"] for l in attempt.retry],
                "recovered": len({l.grade["reward"] for l in attempt.retry}) > 1,
                "worker": stats,
                "learner": footprint(),
            }
            cases.append(row)
            print(
                f"shared={shared} case={index} recovery={row['recovered']} calls={stats['turns']}",
                file=sys.stderr,
                flush=True,
            )
        live = footprint()
    print(
        json.dumps(
            {
                "sha256": digest.hexdigest(),
                "start": start,
                "live": live,
                "cases": cases,
                "setup_ns": setup,
                "cold": elapsed[0],
                "warm": elapsed[1:],
                "elapsed_ns": sum(elapsed[1:]),
                "system_page_events": {k: v - pages[k] for k, v in pressure().items()},
            }
        )
    )


def run(mode):
    row = json.loads(subprocess.check_output([sys.executable, "-B", __file__, mode], text=True, timeout=600))
    if min(*row["start"], *row["live"]) <= 0:
        raise RuntimeError("missing memory")
    return dict(
        step_summary([row]),
        sha256=row["sha256"],
        cases=row["cases"],
        system_page_events=row["system_page_events"],
    )


if __name__ == "__main__":
    if len(sys.argv) > 1:
        child(sys.argv[1] == "share")
    else:
        before, after = run("replay"), run("share")
        rescued = sum(c["recovered"] for c in after["cases"])
        save(
            "RL-21",
            __file__,
            before,
            after,
            [
                {
                    "name": "Real terminal grades",
                    "passed": before["sha256"] == after["sha256"],
                    "detail": "Check every failed command, retry, response and private terminal grade against full restart and replay.",
                },
                {
                    "name": "All work counted",
                    "passed": all(
                        b["worker"]["turns"] - a["worker"]["turns"] == i
                        for i, (b, a) in enumerate(zip(before["cases"], after["cases"], strict=True), 1)
                    ),
                    "detail": "Each pair includes eight failed and eight retried continuations. Restart replays one healthy inspection per group.",
                },
                {
                    "name": "Relative signal",
                    "passed": rescued > 0,
                    "detail": f"Variable grades recovered in {rescued} of {len(CASES)} deliberately collapsed groups.",
                },
            ],
            "Force one failed prefix and eight identical submissions. Resample eight real Qwen continuations two commands earlier, using the same independent random streams on each path. Include all tool calls and private grades. No optimizer time. One cold and three warm group pairs. This measures recovery on deliberate failures and does not estimate their natural frequency. Report trainer and worker memory separately with system-wide page pressure.",
            capability="RL-21",
        )
