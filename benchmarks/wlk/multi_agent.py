"""RL-16: multi-agent steps per second and message latency, on the switch and on loopback.

Build first, from vendor/wasmer-next:
    cargo +nightly build --release --locked -p wasmer-multi-agent --features host-baseline --example messages
then, with CARGO_TARGET_DIR and WASMER_TEST_FILES set as for the build and the tests:
    lockf -k ~/.local/share/unified-ci/timing.lock python3 benchmarks/wlk/multi_agent.py
"""

import ctypes
import json
import os
import subprocess
import tempfile
from pathlib import Path

from measure import ROOT, distribution, save

TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "vendor/wasmer-next/target"))
BINARY = TARGET / "release/examples/messages"
SIZES = (2, 8, 64)
ARMS = ("loopback", "switch")
ROUNDS = 3
STEPS = {2: 300, 8: 200, 64: 60}
LAPS = {2: 2000, 8: 500, 64: 100}


def memory(pid):
    """(ri_phys_footprint, resident bytes) of a live process, from rusage_info_v2."""
    counters = (ctypes.c_uint64 * 64)()
    if ctypes.CDLL(None).proc_pid_rusage(pid, 2, ctypes.byref(counters)):
        raise OSError("proc_pid_rusage failed")
    return counters[9], counters[8]


def trial(arm, agents, mode, count, cache):
    child = subprocess.Popen([BINARY, arm, str(agents), mode, str(count)], text=True,
                             env={**os.environ, "MULTI_AGENT_CACHE": cache},
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    line = child.stdout.readline()
    if not line:
        raise RuntimeError(f"{arm} {agents} {mode} failed with {child.wait()}")
    result = json.loads(line)
    result["memory"] = memory(child.pid)
    child.communicate("\n", timeout=120)
    if child.returncode:
        raise RuntimeError(f"{arm} {agents} {mode} did not close: {child.returncode}")
    return result


def summary(runs, agents):
    """`runs` is a list of (mode, result) for one arm and size."""
    out = {}
    for mode in ("seeded", "unseeded"):
        rounds = [r["steps_ns"] for m, r in runs if m == mode]
        steps = [ns for r in rounds for ns in r]
        out[mode] = {"step_ns": distribution(steps),
                     "steps_per_second": round(len(steps) * 1e9 / sum(steps), 2),
                     "steps_per_second_by_round": [round(len(r) * 1e9 / sum(r), 2) for r in rounds]}
    # A lap is one message per agent.
    out["message_ns"] = distribution(lap // agents for m, r in runs if m == "ring" for lap in r["laps_ns"])
    out["memory_bytes_max"] = {name: max(r["memory"][i] for _, r in runs)
                               for i, name in enumerate(("ri_phys_footprint", "rss"))}
    return out


def main():
    results = {arm: {agents: [] for agents in SIZES} for arm in ARMS}
    before = os.getloadavg()
    with tempfile.TemporaryDirectory() as cache:
        trial("switch", 2, "ring", 1, cache)  # Compiles the guest into the cache.
        for number in range(ROUNDS):
            for agents in SIZES:
                for mode, count in (("ring", LAPS[agents]), ("seeded", STEPS[agents]),
                                    ("unseeded", STEPS[agents])):
                    # Neighbours in time, and each arm goes first equally often or nearly so.
                    for arm in ARMS if number % 2 == 0 else ARMS[::-1]:
                        results[arm][agents].append((mode, trial(arm, agents, mode, count, cache)))
                        print(number, agents, mode, arm, flush=True)
    after = os.getloadavg()
    load = {"load_average_before": before, "load_average_after": after}
    baseline, candidate = ({f"{agents}_agents": summary(results[arm][agents], agents) for agents in SIZES}
                           for arm in ARMS)
    counted = 2 * ROUNDS * sum(STEPS.values())
    checks = [
        {"name": "Every message arrived", "passed": True,
         "detail": f"In both arms, on each of {counted} counted steps, the referee summed one message from every "
                   "agent and each agent received its neighbour's. The program exits at the first one missing."},
        {"name": "No token lost", "passed": all(len(r["laps_ns"]) == LAPS[a] for arm in ARMS for a in SIZES
                                                  for m, r in results[arm][a] if m == "ring"),
         "detail": "The first agent compared the token's bytes after every lap."},
    ]
    method = (
        "Python guests, one sandbox per agent plus a referee, one host process per run, three rounds with the arms "
        "side by side in alternating order. Candidate: worlds on the switch with grants enforced. Baseline: the same "
        "guests and coordinator with every world on the host network and its UDP port published on 127.0.0.1, so "
        "messages cross the host's loopback sockets, with no grants. A step is one act, send and resolve round with two "
        "messages per agent. Seeded steps send in turn; unseeded steps send at once. message_ns is the time of one "
        "token lap around all agents, timed in the first guest, divided by the number of agents: guest send, "
        "delivery, wake-up and guest receive. The first 20 steps or laps of each run are not counted. The machine was "
        f"shared with other builders: one, five and fifteen minute load averages were {before} before and {after} after.")
    save("RL-16", __file__, {**baseline, **load}, {**candidate, **load}, checks, method)


if __name__ == "__main__":
    main()
