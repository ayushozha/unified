"""Time eight real continuations of each training prompt, counting all replay."""

import hashlib
import json
import sys
from dataclasses import replace
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chronolab_scenarios import scenario
from chronolab_sources import sources
from chronolab_worker import IncidentWorker

CASES = (3, 7, 11)
PREFIX = ("reconcile", "settle", "filter")
BRANCHES = ("observe", "tighten", "relax", "hedge", "retrain", "restock", "borrow", "repay")


def invoke(worker, command):
    result = worker.turn(command)
    if not result["ok"]:
        raise ValueError(result)
    return result


def prefix(worker, case):
    worker.open(case)
    for action in PREFIX:
        invoke(worker, f"<python>{action}()</python>")


def run(share):
    page_start = pressure()
    begin = perf_counter_ns()
    with IncidentWorker() as worker:
        start = worker.stats()["memory"]
        setup = perf_counter_ns() - begin
        samples = []
        groups = []
        digest = hashlib.sha256()
        for index in CASES:
            case = scenario("train", index)
            path = f"/app/{case.service}.py"
            body = sources(replace(case, service=None))[path]
            edit = f'<patch file="{path}">{body}</patch>'
            group = perf_counter_ns()
            if share:
                prefix(worker, case)
                worker.save(0)
            for action in BRANCHES:
                timer = perf_counter_ns()
                if share:
                    worker.restore(0)
                else:
                    prefix(worker, case)
                branch = [
                    invoke(worker, f"<python>{action}()</python>"),
                    invoke(worker, edit),
                    invoke(worker, "<submit/>"),
                ]
                grade = worker.grade()
                samples.append(perf_counter_ns() - timer)
                if not branch[-1]["submitted"] or not all(
                    grade[key] for key in ("valid", "ledger", "services")
                ):
                    raise ValueError(grade)
                digest.update(json.dumps([branch, grade], sort_keys=True).encode())
            groups.append(perf_counter_ns() - group)
        stats = worker.stats()
        live = stats["memory"]
        if min(*start, *live) <= 0:
            raise RuntimeError("no worker memory sample")
    row = {
        "start": start,
        "live": live,
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
        "setup_ns": setup,
    }
    return dict(
        step_summary([row]),
        sha256=digest.hexdigest(),
        tool_calls=stats["turns"],
        group_ns=groups,
        overall_branches_per_second=round(len(samples) * 1e9 / sum(groups), 3),
        system_page_events={key: n - page_start[key] for key, n in pressure().items()},
    )


if __name__ == "__main__":
    before = run(False)
    after = run(True)
    count = len(CASES) * len(BRANCHES)
    save(
        "RL-12h",
        __file__,
        before,
        after,
        [
            {
                "name": "Controlled terminal states",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Matched all {count} paired continuations, including independent private grades, across three compound incidents.",
            },
            {
                "name": "All work counted",
                "passed": before["tool_calls"] == count * 6
                and after["tool_calls"] == count * 3 + len(CASES) * len(PREFIX),
                "detail": f"Counted {before['tool_calls']} public tool calls with replay and {after['tool_calls']} with checkpoints.",
            },
        ],
        "Run two sequential release workers with the verified Python fixtures. Each runs eight branches of three scenarios. Replay opens a case and repeats the same first three commands each time. Sharing saves the prefix once per case. Per-branch time includes initialization or restore, the three continuation calls, transport and private grade. The shared prefix is outside the branch sample but included in group_ns and overall_branches_per_second. Worker startup and training are excluded. Read physical footprint and RSS in the worker after startup and after all groups. Page counts are system-wide. Only 23 warm branch times per mode.",
        capability="RL-12",
    )
