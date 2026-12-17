"""Compare real flat CPU LoRA updates with serial vs grouped command generation."""

import hashlib
import json
import subprocess
import sys
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary
from python_world import footprint

CASES = (0, 3, 2, 1)


def child(mode):
    if mode not in ("serial", "group", "replay", "tree"):
        raise ValueError("unknown training mode")
    serial = mode == "serial"
    pages = pressure()
    start = footprint()
    begin = perf_counter_ns()
    sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
    from chronolab_scenarios import scenario
    from chronolab_worker import IncidentWorker
    from incident_grpo import SEED, TEMPERATURE, Learner
    from incident_rollout import GROUP, rollout
    from qwen_model import digest
    from qwen_policy import Policy

    policy = Policy(SEED, TEMPERATURE)
    learn = Learner(policy, len(CASES))
    frozen = digest(policy.net, False)
    before = digest(policy.net, True)
    evidence = hashlib.sha256()
    groups = []
    with IncidentWorker() as worker:
        setup = perf_counter_ns() - begin
        for case in CASES:
            clock = perf_counter_ns()
            fork = 1 + case % 3 if mode in ("replay", "tree") else 0
            lanes = rollout(
                worker,
                policy,
                scenario("train", case),
                SEED + case * GROUP,
                serial=serial,
                fork=fork,
                replay=mode == "replay",
            )
            sampled = perf_counter_ns()
            stats = learn.train(lanes)
            end = perf_counter_ns()
            row = {
                "case": case,
                "prefix": fork,
                "elapsed_ns": end - clock,
                "sampling_ns": sampled - clock,
                "learning_ns": end - sampled,
                "stats": stats,
                "memory": footprint(),
                "worker": worker.stats(),
                "rewards": [lane.grade["reward"] for lane in lanes],
            }
            for lane in lanes:
                trace = [(s.command.text, s.command.tokens, s.reply) for s in lane.steps]
                evidence.update(json.dumps([trace, lane.grade], sort_keys=True).encode())
            if row["worker"]["saved"] or len(lanes) != GROUP:
                raise RuntimeError("unfinished batch")
            print(
                f"mode={mode} case={case} steps={row['worker']['turns']} loss={stats['loss']:.6g} gradient={stats['gradient']:.6g}",
                file=sys.stderr,
                flush=True,
            )
            groups.append(row)
        live = footprint()
    after = digest(policy.net, True)
    if before == after or frozen != digest(policy.net, False) or min(*start, *live) <= 0:
        raise RuntimeError("weight or memory invariant failed")
    print(
        json.dumps(
            {
                "sha256": evidence.hexdigest(),
                "base": frozen,
                "adapter_before": before,
                "adapter_after": after,
                "start": start,
                "live": live,
                "setup_ns": setup,
                "groups": groups,
                "system_page_events": {k: v - pages[k] for k, v in pressure().items()},
            }
        )
    )


def run(kind):
    row = json.loads(subprocess.check_output([sys.executable, "-B", __file__, kind], text=True, timeout=900))
    groups = row["groups"]
    warm = [g["elapsed_ns"] for g in groups[1:]]
    row.update(cold=groups[0]["elapsed_ns"], warm=warm, elapsed_ns=sum(warm))
    return dict(
        step_summary([row]),
        **{
            k: row[k]
            for k in ("sha256", "base", "adapter_before", "adapter_after", "groups", "system_page_events")
        },
    )


if __name__ == "__main__":
    if len(sys.argv) > 1:
        child(sys.argv[1])
    else:
        before, after = run("serial"), run("group")
        save(
            "RL-12j",
            __file__,
            before,
            after,
            [
                {
                    "name": "Complete commands and grades",
                    "passed": before["sha256"] == after["sha256"],
                    "detail": "Compare all emitted command tokens, public results and terminal private grades across all four training tiers.",
                },
                {
                    "name": "Frozen base",
                    "passed": before["base"] == after["base"]
                    and before["adapter_before"] == after["adapter_before"]
                    and all(x["adapter_before"] != x["adapter_after"] for x in (before, after)),
                    "detail": "Each process checks every frozen weight again after its last update. Learned adapters can differ in low bits.",
                },
                {
                    "name": "On-policy learning",
                    "passed": all(
                        g["stats"]["max_logp_error"] <= 2e-4 and g["stats"]["gradient"] > 0
                        for m in (before, after)
                        for g in m["groups"]
                    ),
                    "detail": "Each group verified recorded log probabilities and a finite nonzero gradient.",
                },
            ],
            "Fresh CPU processes with four training cases and eight trajectories per case. Same opening snapshot and same per-lane seed for each group. Serial mode asks for one policy command at a time. Batch mode groups active requests. Each step includes sampling, guest execution, terminal grades and the entire optimizer update. Shared opening setup is charged in each step. The first step is separate. Only three warm samples per process. Process physical footprint and RSS measured separately for the learner and worker. System page counters include all processes.",
            capability="RL-12",
        )
