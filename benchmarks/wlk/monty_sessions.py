"""Compare Monty and the Wasmer adapter with identical stateful feeds."""

import hashlib
import json
from time import perf_counter_ns

from measure import save, step_summary
from pydantic_monty import Monty as Upstream
from python_world import footprint
from wasmer_rl.monty import Monty

STEPS = 20
SESSIONS = 3


def measure(engine):
    series = []
    digest = hashlib.sha256()
    for i in range(SESSIONS):
        start = footprint()
        begin = perf_counter_ns()
        calls = []

        def advance(value, *, by, calls=calls):
            calls.append((value, by))
            return value + by

        with engine() as pool, pool.checkout() as session:
            setup = perf_counter_ns() - begin
            times = []
            expected = i
            for step in range(STEPS):
                code = "total=advance(total, by=delta)\ntotal"
                inputs = {"delta": step + 1}
                if step == 0:
                    inputs["total"] = i
                before = perf_counter_ns()
                answer = session.feed_run(code, inputs=inputs, external_lookup={"advance": advance})
                times.append(perf_counter_ns() - before)
                if (
                    len(calls) != step + 1
                    or calls[-1] != (expected, step + 1)
                    or answer != expected + step + 1
                ):
                    raise ValueError("feed diverged")
                expected = answer
                digest.update(json.dumps([i, step, answer, calls[-1]]).encode())
            series.append(
                {
                    "start": start,
                    "live": footprint(),
                    "setup_ns": setup,
                    "cold": times[0],
                    "warm": times[1:],
                    "elapsed_ns": sum(times[1:]),
                }
            )
    return dict(step_summary(series), sha256=digest.hexdigest())


if __name__ == "__main__":
    before = measure(Upstream)
    after = measure(Monty)
    save(
        "INT-02",
        __file__,
        before,
        after,
        [
            {
                "name": "State and host call parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"{SESSIONS} fresh sessions per runtime, {STEPS} feeds each. Checked each keyword argument, running total, and callback count.",
            }
        ],
        "Install pydantic-monty==1.7.0 and the release Python SDK. Set WASMER_TEST_FILES and put the "
        "Monty worker on PATH. Time synchronous feed_run including one host call and a trailing expression. "
        "Run upstream first, then the offline guest. Separate checkout from the first and later feeds. "
        "Memory covers the host process only. The Monty worker is a separate process, so the figures "
        "cannot be used to compare total memory. Peak use and compression were unmeasured.",
    )
