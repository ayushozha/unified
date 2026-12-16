"""Measure the cost of an optional wall-clock backstop with native fuel enabled."""

from hashlib import sha256
from struct import pack
from time import perf_counter_ns

from wasmer_rl import AgentBudget, WorldConfig

from measure import ROOT, save, step_summary
from python_world import footprint

COUNTER = ROOT / "vendor/wasmer-next/lib/sdk/world/tests/fixtures/counter.wat"
COUNT = 4096
FUEL = 1000
REPEATS = 6


def trial(timeout_ms):
    source = COUNTER.read_bytes()
    start = footprint()
    before = perf_counter_ns()
    world = WorldConfig(pages=1, fuel=FUEL, timeout_ms=timeout_ms).create(source)
    budget = AgentBudget(calls=COUNT + 1, fuel=(COUNT + 1) * FUEL)
    world.attach_budget(budget)
    setup = perf_counter_ns() - before
    digest = sha256()
    samples = []

    def step():
        before = perf_counter_ns()
        result = world.call("step", 1)
        samples.append(perf_counter_ns() - before)
        digest.update(pack("<i", result))

    step()
    begin = perf_counter_ns()
    for _ in range(COUNT):
        step()
    duration = perf_counter_ns() - begin
    fuel, left = budget.remaining
    if left or not 0 < fuel < (COUNT + 1) * FUEL:
        raise ValueError("unexpected charge")
    return dict(cold=samples[0], warm=samples[1:], setup_ns=setup, start=start, live=footprint(),
                elapsed_ns=duration, sha256=digest.hexdigest(), remaining=fuel)


def summary(rows):
    return dict(step_summary(rows), sha256=sorted({r["sha256"] for r in rows}),
                remaining=sorted({r["remaining"] for r in rows}))


if __name__ == "__main__":
    rows = {None: [], 1000: []}
    for i in range(REPEATS):
        for limit in ((None, 1000) if i % 2 == 0 else (1000, None)):
            rows[limit].append(trial(limit))
    before, after = (summary(rows[key]) for key in (None, 1000))
    expected = sha256(b"".join(pack("<i", 2 * i) for i in range(1, COUNT + 2))).hexdigest()
    save("SDK-15", __file__, before, after, [
        {"name": "Exact output", "passed": before["sha256"] == after["sha256"] == [expected],
         "detail": f"Each run must return the first {COUNT + 1} positive even numbers. Expected {expected}."},
        {"name": "Equivalent charges", "passed": before["remaining"] == after["remaining"]
         and len(before["remaining"]) == 1, "detail": "All trials must charge the same fuel and all calls."},
    ], f"Measure {REPEATS} sequential pairs, alternating which goes first. Both use native fuel. Add a "
       f"one-second deadline in the timed path. One initialization and {COUNT} warm calls per trial. "
       "Exclude the first call from throughput. Memory includes process caches. Compression was not tracked.")
