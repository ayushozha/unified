"""Run Monty's pinned loop through both Python pool APIs. One driver at a time."""

import hashlib
import json
import os
import statistics
import subprocess
import sys
from importlib.metadata import version
from pathlib import Path
from time import perf_counter_ns as clock

from measure import distribution, save
from python_world import footprint

MONTY_COMMIT = "46a2daa8a6273216bd3969d23576bfcfa998b460"
POOL_SHA = "d844ff9ed9342ab08cd3e82c1f642892924725d56a518114a4087dd8e7123695"
LOOP_SHA = "f263732905f49d6d1515cbb86e2d2dc32efabb6d2f61895cdd10596392ba6def"
REPEATS = 100
ORDERS = (("monty", "compiled"), ("compiled", "monty")) * 2


def workload(file, digest):
    root = Path(os.environ["MONTY_ROOT"]) / "crates/monty-bench/benches"
    for name, expected in (("pool.rs", POOL_SHA), ("python/pool/" + file, digest)):
        content = (root / name).read_bytes()
        if hashlib.sha256(content).hexdigest() != expected:
            raise ValueError(f"Expected upstream source at {MONTY_COMMIT} for {name}")
    return content.decode()


def child(backend, source, tool, count, reply, expected):
    if backend == "monty":
        from pydantic_monty import Monty

        options = {"max_checkouts_per_worker": None}
    elif backend == "compiled":
        from wasmer_rl.compiled import Monty

        options = {"exchanges": 1024} if count >= 63 else {}
    else:
        raise ValueError(backend)
    reference = list(range(count))
    digest = hashlib.sha256()
    timings = []
    start = footprint()
    with Monty(**options) as pool:
        for _ in range(REPEATS + 1):
            calls = []

            def respond(i, seen=calls):
                seen.append(i)
                return reply

            begin = clock()
            with pool.checkout() as session:
                result = session.feed_run(source, external_lookup={tool: respond})
            timings.append(clock() - begin)
            if backend == "compiled" and session.backend != "wasm":
                raise ValueError("unexpected fallback")
            if type(result) is not type(expected) or result != expected or calls != reference:
                raise ValueError("output or call mismatch")
            digest.update(json.dumps([result, calls]).encode())
        live = footprint()
    return {
        "backend": backend,
        "start": start,
        "live": live,
        "first": timings[0],
        "samples": timings[1:],
        "sha256": digest.hexdigest(),
    }


def metrics(runs):
    samples = [v for r in runs for v in r["samples"]]
    return {
        "first_ns": distribution(r["first"] for r in runs),
        "warm_step_ns": distribution(samples),
        "verified_steps_per_second": round(len(samples) * 1e9 / sum(samples), 2),
        "median_memory_bytes": {
            name: dict(
                zip(
                    ("ri_phys_footprint", "rss"),
                    map(statistics.median, zip(*(r[name] for r in runs), strict=True)),
                    strict=True,
                )
            )
            for name in ("start", "live")
        },
        "sha256": runs[0]["sha256"],
    }


def compare(ident, script, source, tool, count, reply, expected):
    if version("pydantic-monty") != "1.7.0":
        raise ValueError("requires pydantic-monty==1.7.0")
    if len(sys.argv) == 2:
        print(json.dumps(child(sys.argv[1], source, tool, count, reply, expected)))
        return
    runs = []
    for order in ORDERS:
        for backend in order:
            raw = subprocess.check_output([sys.executable, script, backend], text=True, timeout=120)
            runs.append(json.loads(raw))
    if path := os.getenv("UNIFIED_RAW"):
        Path(path).write_text(json.dumps(runs, indent=2) + "\n")
    before, after = [metrics([r for r in runs if r["backend"] == key]) for key in ORDERS[0]]
    print("Warm p50 ns", before["warm_step_ns"]["p50"], after["warm_step_ns"]["p50"])
    save(
        ident,
        script,
        before,
        after,
        [
            {
                "name": "Real callback count, order, values and result",
                "passed": len({r["sha256"] for r in runs}) == 1,
                "detail": f"Each of {len(runs)} fresh processes made {REPEATS + 1} checkouts and {count} calls per checkout. Each callback was invoked on the host.",
            }
        ],
        f"Set MONTY_ROOT to pydantic/monty at {MONTY_COMMIT}. Use CPython 3.14 with pydantic-monty 1.7.0, its worker on PATH and the release SDK. "
        f"The script checks pool.rs and the upstream {tool} loop by SHA256. Both drivers time checkout, feed, callbacks and release. "
        "The pool is outside the timer. Warm samples follow one first use per process. "
        "The Python driver includes Python call overhead and checks results after timing. The upstream Rust driver is a separate measurement. "
        "Memory covers the driver process at the end of the loop, excluding Monty subprocesses. Neither peak usage nor compression was measured.",
        capability=["INT-02", "RT-01"],
    )


if __name__ == "__main__":
    compare("INT-02b", __file__, workload("ext_call_loop.py", LOOP_SHA), "ext_function", 1000, None, None)
