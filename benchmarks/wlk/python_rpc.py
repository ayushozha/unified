"""Compare recorded and replayed synchronous RPC inside the WASIX guest."""

import hashlib
import json
import os
from pathlib import Path
from time import perf_counter_ns

from measure import save, step_summary
from python_world import footprint
from wasmer_rl import WorldConfig

COUNT = 64
TRIALS = 5
DIGEST = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
GUEST = f"""
import hashlib, json, time

digest = hashlib.sha256()
latencies = []
for i in range({COUNT}):
    request = i.to_bytes(4, 'little')
    start = time.perf_counter_ns()
    reply = external_lookup('hash', request)
    latencies.append(time.perf_counter_ns()-start)
    digest.update(reply)
result = json.dumps([latencies, digest.hexdigest()]).encode()
"""


def trial(world, tape, expected):
    start = footprint()
    seen = []

    def tool(data):
        seen.append(int.from_bytes(data, "little"))
        return hashlib.sha256(data).digest()

    begin = perf_counter_ns()
    out = world.exec_rpc(GUEST, replay=tape, tools=None if tape else {"hash": tool}, max_calls=COUNT)
    elapsed = perf_counter_ns() - begin
    if out["reason"] != "exited" or out["code"] != 0 or out["stderr"]:
        raise RuntimeError(out["reason"], out["stderr"])
    samples, actual = json.loads(out["result"])
    if actual != expected or len(samples) != COUNT or min(samples) <= 0 or sum(samples) > elapsed:
        raise ValueError("invalid guest digest, sample count or timers")
    if seen != ([] if tape else list(range(COUNT))) or not out["tape"]:
        raise ValueError("unexpected host requests or missing recording")
    return {
        "start": start,
        "live": footprint(),
        "setup_ns": elapsed - sum(samples),
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
        "invocations": len(seen),
    }, out["tape"]


def main():
    package = (Path(os.environ["WASMER_TEST_FILES"]) / "examples/python--python@3.13.5.webc").read_bytes()
    if hashlib.sha256(package).hexdigest() != DIGEST:
        raise ValueError("unexpected Python package")
    expected = hashlib.sha256(
        b"".join(hashlib.sha256(i.to_bytes(4, "little")).digest() for i in range(COUNT))
    ).hexdigest()
    live, replayed, tapes = [], [], set()
    with WorldConfig(timeout_ms=45000).sandbox([package]) as world:
        for _ in range(TRIALS):
            a, tape = trial(world, None, expected)
            b, restored = trial(world, tape, expected)
            live.append(a)
            replayed.append(b)
            tapes.update((tape, restored))

    def aggregate(runs):
        return dict(step_summary(runs), invocations=sum(r["invocations"] for r in runs), sha256=expected)

    before, after = aggregate(live), aggregate(replayed)
    save(
        "RL-23",
        __file__,
        before,
        after,
        [
            {
                "name": "Guest reply digest and serialized bytes",
                "passed": len(tapes) == 1,
                "detail": f"All {2 * TRIALS} commands matched {expected}. Compared exact tape bytes across runs.",
            },
            {
                "name": "Recorded calls are never reissued",
                "passed": before["invocations"] == COUNT * TRIALS and after["invocations"] == 0,
                "detail": f"{TRIALS} series of {COUNT} live calls. Every replay ran without a registered handler.",
            },
        ],
        "Install the release Python SDK, set WASMER_TEST_FILES to the pinned fixtures, and run on macOS. "
        "Alternate live capture and replay in fresh WASIX Python commands in one offline sandbox. "
        "Time a four-byte request through the 32-byte reply on the guest monotonic clock. "
        "The live callback computes SHA-256. The first request in each command is cold. "
        "The setup field includes all other command time. Throughput uses summed warm call time. "
        "Sample host memory around each command. Compression and peak memory were unmeasured.",
    )


if __name__ == "__main__":
    main()
