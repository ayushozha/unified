"""Compare the exact same host calls with implicit and explicit service grants."""

import hashlib
import json
import os
from pathlib import Path

from measure import save, step_summary
from python_rpc import COUNT, TRIALS, trial
from wasmer_rl import WorldConfig
from wasmer_rl.monty import DIGEST, PACKAGE


def series(package, manifest):
    expected = hashlib.sha256(
        b"".join(hashlib.sha256(i.to_bytes(4, "little")).digest() for i in range(COUNT))
    ).hexdigest()
    live, replay, tapes = [], [], set()
    with WorldConfig(timeout_ms=45000, manifest=manifest).sandbox([package]) as world:
        for _ in range(TRIALS):
            a, tape = trial(world, None, expected)
            b, repeated = trial(world, tape, expected)
            live.append(a)
            replay.append(b)
            tapes.update((tape, repeated))
    return dict(step_summary(live), replay=step_summary(replay), sha256=expected), tapes


def main():
    raw = (Path(os.environ["WASMER_TEST_FILES"]) / PACKAGE).read_bytes()
    if hashlib.sha256(raw).hexdigest() != DIGEST:
        raise ValueError("unexpected Python archive")
    policy = {"package_sha256": [DIGEST], "commands": ["python"], "stdin": True, "host_tools": ["hash"]}
    before, reference = series(raw, None)
    after, restricted = series(raw, json.dumps(policy))
    save(
        "AGT-25a",
        __file__,
        before,
        after,
        [
            {
                "name": "Exact service permission",
                "passed": reference == restricted
                and len(reference) == 1
                and before["sha256"] == after["sha256"],
                "detail": f"Each policy allowed {TRIALS * COUNT} live calls and the same number of replays. All recordings and verified replies were identical.",
            }
        ],
        "Install the optimized SDK and set WASMER_TEST_FILES. On macOS run the live RL-23 SHA-256 workload "
        "and replay each trace. Compare a default sandbox with a second one that grants only its Python WebC, "
        "the Python entrypoint, stdin and the hash tool. No network access. The primary metrics cover live calls "
        "and replay metrics are listed separately. Exclude startup and first calls from warm distributions. "
        "Memory is sampled around guest commands. Peak and compression effects were not measured.",
        capability="AGT-25",
    )


if __name__ == "__main__":
    main()
