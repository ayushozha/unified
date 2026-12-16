"""Compare per-file and batched Git blob hashing inside a checked WASIX package."""

import hashlib
import json
import os
import subprocess
import sys
from time import perf_counter_ns

from measure import save, step_summary
from python_world import footprint
from wasix_shell import call, shell_image

GROUPS = 16
FILES = 4


def trial(grouped):
    t = perf_counter_ns()
    with shell_image(os.environ["WASMER_RL_WHEELS"], commands=("dash", "git"), timeout_ms=90_000) as guest:
        call(guest, "git", "init", "-q", "--template=", "-b", "main", stdin=b"")
        setup = perf_counter_ns() - t
        start = footprint()
        digest = hashlib.sha256()
        samples = []
        names = [f"sample {i}" for i in range(FILES)]
        for i in range(GROUPS):
            expected = bytearray()
            for j, name in enumerate(names):
                data = f"{i} {j}\n".encode() * 256
                call(guest, "dash", "-ec", 'cat > "$1"', "write", name, stdin=data)
                blob = f"blob {len(data)}\0".encode() + data
                expected.extend(hashlib.sha1(blob, usedforsecurity=False).hexdigest().encode() + b"\n")
            before = perf_counter_ns()
            if grouped:
                output = call(guest, "git", "hash-object", "-w", "--", *names, stdin=b"")
            else:
                output = b"".join(
                    call(guest, "git", "hash-object", "-w", "--", name, stdin=b"") for name in names
                )
            samples.append(perf_counter_ns() - before)
            if output != expected:
                raise ValueError("wrong object ID or order")
            digest.update(output)
        row = {
            "start": start,
            "live": footprint(),
            "setup_ns": setup,
            "cold": samples[0],
            "warm": samples[1:],
            "elapsed_ns": sum(samples[1:]),
        }
    return dict(step_summary([row]), sha256=digest.hexdigest())


def run(mode):
    return json.loads(subprocess.check_output([sys.executable, "-B", __file__, mode], text=True, timeout=300))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        print(json.dumps(trial(sys.argv[1] == "grouped")))
        raise SystemExit()
    before = run("individual")
    after = run("grouped")
    save(
        "LNG-23",
        __file__,
        before,
        after,
        [
            {
                "name": "Stored blob IDs",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Each mode wrote {FILES * GROUPS} unique objects and independently verified all IDs.",
            }
        ],
        f"Initialize an empty repository with the prepared WASMER_RL_WHEELS cache. Each sample stores {FILES} "
        "files, using separate commands or a single Git invocation. Exclude file creation and the first group "
        "from timing. Each mode uses its own process. Compiled code may be cached. Live memory includes "
        "the object store. Compression is unmeasured.",
    )
