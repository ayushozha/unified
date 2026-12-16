"""DET-07: hold the workload fixed while scaling the number of resident machines."""

import hashlib
import statistics

from measure import distribution, save, trial

N = 16_384
FLEET = 1024


def measure(size):
    runs = [trial("wlk-kernel", "tests::net::switch::measure_ring",
                  WLK_FLEET=1 if size == FLEET else None) for _ in range(5)]
    if any(r["machines"] != size or len(r["cold"]) != size or len(r["warm"]) != N or
           min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0 for r in runs):
        raise ValueError("incomplete switch trial")
    hashes = {bytes(r["sha256"]).hex() for r in runs}
    if len(hashes) != 1:
        raise ValueError("inconsistent traffic across trials")
    return {
        "machines": size,
        "setup_ns": distribution(r["setup_ns"] for r in runs),
        "first_pair_ns": distribution(t for r in runs for t in r["cold"]),
        "warm_pair_ns": distribution(t for r in runs for t in r["warm"]),
        "verified_pairs_per_second": round(len(runs) * N * 1e9 / sum(r["elapsed_ns"] for r in runs), 2),
        "median_memory_bytes": {
            stage: {key: statistics.median(r[stage][i] for r in runs)
                    for i, key in enumerate(("ri_phys_footprint", "rss"))}
            for stage in ("start", "live")
        },
        "sha256_per_run": hashes.pop(),
    }


if __name__ == "__main__":
    before = measure(2)
    after = measure(FLEET)
    expected = hashlib.sha256()
    for i in range(N):
        expected.update(f"GET /{i:08x} HTTP/1.1\r\nHost: service\r\n\r\n".encode())
        expected.update(i.to_bytes(8, "little"))
    save("DET-07", __file__, before, after, [
        {"name": "Wire bytes", "passed": before["sha256_per_run"] == after["sha256_per_run"] == expected.hexdigest(),
         "detail": "Every run matches an independent hash of the ordered HTTP request and UDP tag bytes."},
        {"name": "Peer routing", "passed": after["machines"] == FLEET,
         "detail": "Each receiver checks the TCP source at accept, UDP sender and both payloads. Teardown leaves no listener."},
    ], "Five fresh processes per size, sequential. Each WLK kernel has one task, MemFs and 64 KiB "
       "of synthetic guest memory. Setup includes all connections. One pair is one TCP request and one UDP "
       "datagram sent and read by the next kernel. Latency includes guest copies and checks. Throughput "
       "also includes formatting and hashing. Percentiles use nearest rank. Memory is sampled before setup "
       "and after warm traffic with all kernels resident. Compression is not tracked. No host ports or Wasm execution.")
