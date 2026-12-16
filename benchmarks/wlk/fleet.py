"""Rewind eight live WLK guest memories and the traffic connecting them."""

import hashlib

from measure import distribution, save, step_summary, trial

SIZE = 8
N = 2048


def reference():
    digest = hashlib.sha256()
    charge = 0
    for step in range(N + 1):
        for i in range(SIZE):
            request = f"GET /{i:08x} HTTP/1.1\r\nHost: service\r\n\r\n".encode()
            digest.update(request)
            digest.update(i.to_bytes(8, "little"))
            digest.update(((i + 1) % SIZE).to_bytes(8, "little"))
            if step == 0:
                charge += len(request) + 8 + 768
    return digest.hexdigest(), charge


def measure(rewind, charge):
    runs = [trial("wlk-kernel", "tests::net::switch::fleet::measure_fleet",
                  WLK_REWIND=1 if rewind else None) for _ in range(5)]
    for r in runs:
        if (r["rewind"] != rewind or len(r["warm"]) != N or
                r["charge"] != charge or min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0):
            raise ValueError("mismatched fleet workload or incomplete trial")
    return {
        **step_summary(runs), "machines": SIZE, "queued_charge_bytes": charge,
        "capture_ns": distribution(r["capture_ns"] for r in runs),
        "sha256_per_run": sorted({bytes(r["sha256"]).hex() for r in runs}),
    }


if __name__ == "__main__":
    expected, charge = reference()
    before = measure(False, 0)
    after = measure(True, charge)
    save("CHK-18", __file__, before, after, [
        {"name": "Memory and network parity",
         "passed": before["sha256_per_run"] == after["sha256_per_run"] == [expected],
         "detail": f"All eight memory markers and all sixteen payloads yield {expected} per trial."},
        {"name": "Network state", "passed": after["queued_charge_bytes"] == charge,
         "detail": f"After restore each receiver drains its own pair exactly once. Charge is {charge}."},
    ], "One step is a whole eight-kernel ring. Compare restoring the empty starting state and "
       "sending again with restoring the paused group after the sends. Both modes replace all eight "
       "guest memory buffers and drain the ring. Each read checks the sender, bytes and local memory "
       "marker before overwriting it. Throughput includes digest calculation. Five sequential fresh "
       "processes per mode. Memory is sampled before setup and after warm steps. No compression "
       "measurement. These are WLK guest buffers. The separate Wasmer integration test runs compiled Wasm.")
