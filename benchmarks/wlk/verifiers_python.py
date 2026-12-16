"""Measure the same persistent WASIX notebook through Prime and directly."""

import asyncio
import hashlib
import json
from contextlib import ExitStack
from time import perf_counter_ns

from datasets import Dataset
from measure import save, step_summary
from python_world import footprint
from verifiers import legacy as vf
from verifiers.legacy.types import ToolCall
from wasmer_rl.monty import Monty
from wasmer_rl.verifiers import WasmerPythonEnv

SESSIONS = 3
CELLS = 21


async def series(env):
    digest = hashlib.sha256()
    runs = []
    for seed in range(SESSIONS):
        start = footprint()
        with ExitStack() as stack:
            before = perf_counter_ns()
            if env is None:
                pool = stack.enter_context(Monty())
                session = stack.enter_context(pool.checkout())
            else:
                state = await env.setup_state(vf.State())
            setup = perf_counter_ns() - before
            times = []
            try:
                for i in range(CELLS):
                    code = f"x={seed}\nx" if i == 0 else f"x+={i}\nx"
                    if env is not None:
                        call = ToolCall(name="python", id=str(i), arguments=json.dumps({"code": code}))
                        messages = [vf.AssistantMessage(tool_calls=[call])]
                    t = perf_counter_ns()
                    if env is None:
                        error, result, events = session.feed_cell(code)
                        if error or events:
                            raise ValueError("invalid direct reply")
                        text = f"Out[{i + 1}]: {result}"
                    else:
                        text = (await env.env_response(messages, state))[0].content
                    times.append(perf_counter_ns() - t)
                    if text != f"Out[{i + 1}]: {seed + i * (i + 1) // 2}":
                        raise ValueError("wrong notebook state")
                    digest.update(json.dumps([seed, i, text]).encode())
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
            finally:
                if env is not None:
                    await env.release_python(state)
    result = step_summary(runs)
    return dict(
        result,
        sha256=digest.hexdigest(),
        median_setup_plus_first_ns=sorted(r["setup_ns"] + r["cold"] for r in runs)[len(runs) // 2],
    )


async def main():
    env = WasmerPythonEnv(dataset=Dataset.from_list([{"question": "Return the running sum.", "answer": "0"}]))
    direct = await series(None)
    prime = await series(env)
    save(
        "INT-06",
        __file__,
        direct,
        prime,
        [
            {
                "name": "Cell output and namespace parity",
                "passed": direct["sha256"] == prime["sha256"],
                "detail": f"Checked {SESSIONS * CELLS} numbered returns per path over {SESSIONS} isolated sessions.",
            }
        ],
        "Use the optimized SDK with the verifiers extra and pinned WASMER_TEST_FILES on macOS. "
        "Run the same WASIX notebook first through direct feed_cell, then through Prime tool messages. "
        "Compare setup plus first call because the Prime guest starts lazily. Later cell times include "
        "display formatting but exclude creating the input message and model inference. Measure both "
        "process memory counters while the guest is live. Peak use and compression were not measured.",
    )


if __name__ == "__main__":
    asyncio.run(main())
