"""Compare a fixed-size Darwin object with incremental growth, one process per run."""

import hashlib
import statistics

from measure import save, step_summary, trial

WRITES = 4097
CHUNK = 1024


def measure(growing):
    runs = [trial("wlk-kernel", "tests::mapped::measure_shared_growth",
                  WLK_GROW="1" if growing else None) for _ in range(5)]
    if any(row["growing"] != growing or len(row["warm"]) + 1 != WRITES or
           min(*row["start"], *row["live"], row["elapsed_ns"], row["resident"]) <= 0 for row in runs):
        raise ValueError("incomplete memory or timing measurements")
    summary = step_summary(runs)
    summary.update(lengths=sorted({r["length"] for r in runs}),
                   sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
                   median_object_resident_bytes=statistics.median(r["resident"] for r in runs))
    return summary


if __name__ == "__main__":
    fixed, grown = measure(False), measure(True)
    expected = hashlib.sha256(b"".join(bytes([i % 251]) * CHUNK for i in range(WRITES))).hexdigest()
    save("CI-02", __file__, fixed, grown, [
        {"name": "All payloads", "passed": fixed["sha256"] == grown["sha256"] == [expected],
         "detail": f"Five runs per mode matched the independent SHA-256 {expected}."},
        {"name": "Logical size", "passed": fixed["lengths"] == grown["lengths"] == [WRITES * CHUNK],
         "detail": f"Each process asserted the final size of {WRITES * CHUNK} bytes and every readback."},
    ], "Five fresh release processes per mode, sequential on macOS. Compare the supported fixed-size "
       "case to resizing before each 1 KiB write on the patched host. The original grow operation "
       "failed, so there is no pre-fix growth latency. Time includes reading each chunk back. "
       "Throughput includes hashing. Process footprint and RSS exclude most unmapped shared memory, "
       "so object residency is sampled separately with mincore after timing. Compression is not tracked.",
       capability="ENG-13")
