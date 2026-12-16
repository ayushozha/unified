"""Measure a Wasmer step directly and through the trainer-facing JSON tool."""

import hashlib
import json
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint
from wasmer_rl import Program
from wasmer_rl.gymnasium import WorldEnv
from wasmer_rl.trl import WasmerEnvironment

EPISODE = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/episode.wat"
TURNS = 257
RUNS = 7
ACTIONS = 2


def series(template, adapter):
    runs = []
    digest = hashlib.sha256()
    for seed in range(RUNS):
        start = footprint()
        t = perf_counter_ns()
        env = (
            WasmerEnvironment(template, actions=ACTIONS, max_turns=TURNS)
            if adapter
            else WorldEnv(template, ACTIONS)
        )
        first = env.reset(seed=seed)
        initial = json.loads(first)["observation"] if adapter else first[0]
        setup = perf_counter_ns() - t
        if initial != seed:
            raise ValueError("reset drift")
        total = 0
        times = []
        for turn in range(TURNS):
            action = (turn + seed) % ACTIONS
            t = perf_counter_ns()
            result = env.step(action)
            times.append(perf_counter_ns() - t)
            if adapter:
                row = json.loads(result)
                obs, reward = row["observation"], row["reward"]
                if row["terminated"] or row["truncated"] != (turn == TURNS - 1):
                    raise ValueError("unexpected rollout boundary")
            else:
                obs, reward, terminal, truncated, _ = result
                if terminal or truncated:
                    raise ValueError("unexpected environment stop")
            total += action
            if (obs, reward) != (seed + total, float(action)):
                raise ValueError("wrong score or observation")
            digest.update(json.dumps([seed, turn, obs, reward]).encode())
        if adapter and env.get_reward() != total:
            raise ValueError("wrong total")
        runs.append(
            {
                "start": start,
                "live": footprint(),
                "setup_ns": setup,
                "cold": times[0],
                "warm": times[1:],
                "elapsed_ns": sum(times[1:]),
            }
        )
    return dict(step_summary(runs), sha256=digest.hexdigest())


def main():
    template = Program(EPISODE.read_bytes()).create()
    before = series(template, False)
    after = series(template, True)
    save(
        "INT-04",
        __file__,
        before,
        after,
        [
            {
                "name": "Per-step and total reward parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Compared {TURNS * RUNS} observations and rewards per path across {RUNS} isolated episodes. Checked the trainer turn budget and cumulative reward.",
            }
        ],
        "Install the optimized SDK with the gym extra and run on macOS. Measure direct WorldEnv.step and "
        "then the TRL step tool including JSON output. Exclude caller parsing, model sampling, validation "
        "and reset from warm step latencies. The separate CPU optimizer receipt covers real model execution. "
        "The direct path is stopped by this driver at the same turn limit. Host memory includes the "
        "shared program. Peak and compression were not measured.",
    )


if __name__ == "__main__":
    main()
