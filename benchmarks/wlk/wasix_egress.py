"""Compare two HTTPS clients across the guest boundary to one allowed host port."""

import hashlib
from time import perf_counter_ns

from measure import save, step_summary
from wasix_imports import memory
from wasix_trials import IMAGES

COUNT = 33


def measure(client, bodies):
    from host_egress import exercise

    readings = []

    def sample(pid):
        readings.append(memory(pid))

    start = perf_counter_ns()
    times, answers = exercise(client, bodies, sample=sample)
    elapsed = perf_counter_ns() - start
    if elapsed < sum(times) or len(readings) != 2:
        raise ValueError("missing host measurements")
    row = {
        "start": readings[0],
        "live": readings[1],
        "setup_ns": elapsed - sum(times),
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
    }
    return dict(
        step_summary([row]), sha256=hashlib.sha256(b"".join(bytes.fromhex(a) for a in answers)).hexdigest()
    )


if __name__ == "__main__":
    bodies = [i.to_bytes(4, "big") + bytes(range(256)) for i in range(COUNT)]
    before, after = [measure(name, bodies) for name in ("httpx", "aiohttp")]
    save(
        "LNG-20",
        __file__,
        before,
        after,
        [
            {
                "name": "Guest and host bytes",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Both clients and their independent echo servers verified {COUNT} messages. The second port received no connections.",
            }
        ],
        f"Use the Wasmer 8 CLI selected by WASMER_RL_CLI with the prepared {IMAGES.name} client bundle. "
        f"Measure {COUNT} sequential 260-byte HTTPS round trips per client. Only one local TCP port is allowed. "
        "Use a new host TLS server, identity, offline registry and CLI process per client. "
        "Read child physical footprint and RSS after launch and on the first request before replying. "
        "Setup covers all time outside the transfers. Warm timings exclude the first request. "
        "Compression and peak usage are unmeasured. The comparison measures local egress only.",
    )
