"""Compare fresh sends with rewinding fixed, paused WLK queues."""

import hashlib

from measure import distribution, save, step_summary, trial

STEPS = 8192
REQUEST = b"GET /00000000 HTTP/1.1\r\nHost: service\r\n\r\n" + bytes(8)


def measure(rewind, *, whole=False):
    name = "measure_switch_checkpoint" if whole else "measure_namespace_queues"
    charge = len(REQUEST) + 768 + (len(b"backendnext") + 768 if whole else 0)
    runs = [trial("wlk-kernel", f"tests::net::switch::{name}",
                  WLK_REWIND=1 if rewind else None) for _ in range(5)]
    for r in runs:
        if (r["rewind"] != rewind or len(r["warm"]) != STEPS
                or min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0
                or r["charge"] != (charge if rewind else 0)):
            raise ValueError("wrong mode, queue charge or incomplete trial")
    metrics = step_summary(runs)
    metrics["sha256_per_run"] = sorted({bytes(r["sha256"]).hex() for r in runs})
    if rewind:
        metrics["queue_capture_ns"] = distribution(r["capture_ns"] for r in runs)
        metrics["queued_charge_bytes"] = runs[0]["charge"]
    return metrics


if __name__ == "__main__":
    before = measure(False)
    after = measure(True)
    expected = hashlib.sha256(REQUEST * (STEPS + 1)).hexdigest()
    save("CHK-17a", __file__, before, after, [
        {"name": "Traffic parity",
         "passed": before["sha256_per_run"] == after["sha256_per_run"] == [expected],
         "detail": f"Expected ordered TCP and UDP output digest per process is {expected}."},
        {"name": "Queued data accounting", "passed": after["queued_charge_bytes"] == len(REQUEST) + 768,
         "detail": "Both endpoints were included and each byte was charged once, plus UDP queue overhead."},
    ], "Five sequential fresh-process trials per mode on the same pair of kernel configurations. Setup "
       "includes binding sockets and connecting. One initial send primes the queues. Each measured step "
       "either sends the same request and datagram or restores the paused namespace queues from the "
       "original image, then checks guest reads and sender. Throughput includes output hashing. "
       "Memory is sampled before setup and after warm transfers. Compression is not tracked.",
       capability="CHK-17")
