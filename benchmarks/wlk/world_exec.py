"""Compare explicit guest Python commands with the source execution helper."""

import hashlib
import os
from pathlib import Path
from time import perf_counter_ns

from wasmer_rl import World

from measure import ROOT, save, step_summary
from python_world import footprint

FIXTURES = Path(os.environ.get("WASMER_TEST_FILES", ROOT / "vendor/wasmer-next/wasmer-test-files"))
PYTHON = FIXTURES / "examples/python--python@3.13.5.webc"
COUNT = 33


def measure(run):
    digest = hashlib.sha256()
    start = footprint()
    times = []
    begin = perf_counter_ns()
    for value in range(COUNT):
        code = f"print(sum(range({value})))"
        before = perf_counter_ns()
        data = run(code)
        times.append(perf_counter_ns() - before)
        if data["code"] or data["reason"] != "exited" or data["stdout_truncated"] or data["stderr"]:
            raise ValueError("incomplete output")
        digest.update(data["stdout"])
    row = dict(start=start, live=footprint(), elapsed_ns=perf_counter_ns() - begin,
               setup_ns=0, cold=times[0], warm=times[1:])
    return dict(step_summary([row]), sha256=digest.hexdigest())


if __name__ == "__main__":
    package = PYTHON.read_bytes()
    started = perf_counter_ns()
    with World.sandbox([package], timeout_ms=120_000) as guest:
        if guest.exec_code("print('ready')")["stdout"] != b"ready\n":
            raise ValueError("failed to warm the guest")
        warmup = perf_counter_ns() - started
        before = measure(lambda src: guest.exec("python", "-c", src))
        after = measure(guest.exec_code)
    expected = hashlib.sha256(b"".join(f"{i * (i-1) // 2}\n".encode() for i in range(COUNT))).hexdigest()
    save("SDK-05", __file__, before, after, [
        {"name": "Exact stdout bytes", "passed": before["sha256"] == after["sha256"] == expected,
         "detail": f"Both guest command forms must produce SHA-256 {expected}."},
    ], f"Use one local Python WebC ({hashlib.sha256(package).hexdigest()}) for sequential trials. "
       f"Initial open and warmup {warmup} ns are separate. Each of {COUNT} calls per path starts a new "
       "guest process. Shared caches may favor the second trial. Memory includes both guest and host. "
       "Set WASMER_TEST_FILES to the workspace fixtures folder. Compression is not tracked.")
