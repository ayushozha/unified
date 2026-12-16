"""Compare the same real coreutils command with default and explicit permissions."""

import hashlib
import json
import os
from pathlib import Path
from time import perf_counter_ns

from wasmer_rl import World

from measure import ROOT, save, step_summary
from python_world import footprint

FILES = Path(os.environ.get("WASMER_TEST_FILES", ROOT / "vendor/wasmer-next/wasmer-test-files"))
UTILS = FILES / "integration/webc/wasmer--coreutils@1.0.25.webc"
COUNT = 100


def trial(package, manifest):
    start = footprint()
    opened = perf_counter_ns()
    with World.sandbox([package], manifest=manifest) as guest:
        setup_ns = perf_counter_ns() - opened
        digest = hashlib.sha256()

        def invoke(value):
            before = perf_counter_ns()
            output = guest.exec("echo", str(value))
            elapsed = perf_counter_ns() - before
            if (output["code"] or output["reason"] != "exited" or output["stderr"]
                    or output["stdout_truncated"] or output["stderr_truncated"]):
                raise ValueError("unexpected guest response")
            digest.update(output["stdout"])
            return elapsed

        cold = invoke(0)
        begin = perf_counter_ns()
        warm = [invoke(i) for i in range(1, COUNT + 1)]
        elapsed_ns = perf_counter_ns() - begin
        row = dict(start=start, live=footprint(), setup_ns=setup_ns, cold=cold,
                   warm=warm, elapsed_ns=elapsed_ns)
    return dict(step_summary([row]), sha256=digest.hexdigest())


if __name__ == "__main__":
    package = UTILS.read_bytes()
    identity = hashlib.sha256(package).hexdigest()
    manifest = json.dumps({"commands": ["echo"], "package_sha256": [identity], "workspace": True})
    before = trial(package, None)
    after = trial(package, manifest)
    expected = hashlib.sha256(b"".join(f"{i}\n".encode() for i in range(COUNT + 1))).hexdigest()
    save("SEC-08", __file__, before, after, [
        {"name": "Identical allowed output", "passed": before["sha256"] == after["sha256"] == expected,
         "detail": f"Each sandbox must produce all {COUNT + 1} lines with digest {expected}."},
    ], f"Use the local coreutils WebC {identity} under WASMER_TEST_FILES. "
       "Sequential trials with fresh sandboxes and matching workspace and network settings. "
       "Only the second checks the archive identity and the entrypoint. Setup and cold invocation "
       "are separate. Process memory includes runtime caches. Compression is not measured.")
