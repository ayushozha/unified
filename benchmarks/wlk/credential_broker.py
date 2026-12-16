"""Actual HTTPS calls and offline replay with synthetic, host-only credentials."""

import hashlib
import json
import os
import sys
from pathlib import Path
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint
from wasmer_rl.credentials import AuthorizedGet, CredentialBroker
from wasmer_rl.monty import PACKAGE

sys.path.insert(0, str(ROOT / "vendor/wasmer-next/lib/sdk/rl-python/tests"))
from credential_service import service

COUNT = 32
TRIALS = 3
PROGRAM = f"""
import time,json
answers=[]
samples=[]
for i in range({COUNT}):
    name='provider' if i%2 else 'api'
    start=time.perf_counter_ns()
    value=external_lookup(name)
    samples.append(time.perf_counter_ns()-start)
    answers.append(int(value))
result=json.dumps([answers,samples]).encode()
"""


def run(broker, peer, tape, expected):
    start = footprint()
    t = perf_counter_ns()
    report = broker.run(PROGRAM, max_calls=COUNT, replay=tape)
    elapsed = perf_counter_ns() - t
    if report["reason"] != "exited" or report["stderr"]:
        raise RuntimeError("guest failed")
    if any(peer.token.encode() in report[k] for k in ("tape", "result", "stderr")):
        raise ValueError("unexpected credential in guest data")
    answers, samples = json.loads(report["result"])
    if answers != expected or len(samples) != COUNT or min(samples) <= 0 or sum(samples) > elapsed:
        raise ValueError("unexpected values or times")
    return {
        "start": start,
        "live": footprint(),
        "setup_ns": elapsed - sum(samples),
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
    }, report["tape"]


def main():
    raw = (Path(os.environ["WASMER_TEST_FILES"]) / PACKAGE).read_bytes()
    live, offline = [], []
    expected = []
    with service() as peer:

        def account(kind):
            return AuthorizedGet(
                peer.url + "/balance",
                credential=lambda: peer.token,
                project=lambda data: str(data["public"]).encode(),
                kind=kind,
                ca_pem=peer.ca,
            )

        broker = CredentialBroker(raw, {"api": account("api_key"), "provider": account("bearer")})
        order = [("/balance", "api_key" if i % 2 == 0 else "bearer", True) for i in range(COUNT)]
        for i in range(TRIALS):
            peer.value = 17 + i
            answers = [peer.value] * COUNT
            expected.extend(answers)
            peer.requests.clear()
            a, tape = run(broker, peer, None, answers)
            if peer.requests != order:
                raise ValueError("wrong authenticated request sequence")
            peer.value = -1
            peer.requests.clear()
            b, replayed = run(broker, peer, tape, answers)
            if peer.requests or tape != replayed:
                raise ValueError("unexpected reissue or tape change")
            live.append(a)
            offline.append(b)
    digest = hashlib.sha256(json.dumps(expected).encode()).hexdigest()
    before = dict(step_summary(live), sha256=digest, requests=COUNT * TRIALS)
    after = dict(step_summary(offline), sha256=digest, requests=0)
    save(
        "AGT-25",
        __file__,
        before,
        after,
        [
            {
                "name": "Verified auth and isolated guest results",
                "passed": len(live) == TRIALS,
                "detail": f"Verified {COUNT * TRIALS} real TLS requests with two header schemes. Checked results, error streams and tapes for the synthetic secret.",
            },
            {
                "name": "No network calls on replay",
                "passed": len(offline) == TRIALS,
                "detail": "Provider data changed before every replay. All guest results matched the prior replies and the server received no new requests.",
            },
        ],
        "Use the release Python SDK, OpenSSL and pinned WASMER_TEST_FILES on macOS. Alternate complete live "
        "and replay commands with a disposable loopback TLS service. Time a single request to projected "
        "reply in the guest. The live series includes a new TLS handshake per call. Separate all other "
        "command time from individual requests. Memory includes the host and loopback server, sampled "
        "around commands. Compression and peak usage were not measured.",
        capability=("AGT-25", "AGT-08", "SEC-09"),
    )


if __name__ == "__main__":
    main()
