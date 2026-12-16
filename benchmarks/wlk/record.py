"""Measure a real WLK pipe transfer with and without syscall and step recording."""

import hashlib
import statistics

from measure import distribution, save, trial

N = 16_384


def measure(enabled):
    runs = [trial("wlk-kernel", "tests::record::measure_pipe",
                  WLK_RECORD="1" if enabled else None) for _ in range(5)]
    if any(len(r["warm"]) != N or min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0
           for r in runs):
        raise ValueError("incomplete pipe trial")
    hashes = {bytes(r["sha256"]).hex() for r in runs}
    tapes = {(bytes(r["tape_hash"]).hex(), r["length"]) for r in runs}
    if len(hashes) != 1 or len(tapes) != 1:
        raise ValueError("output or tape changed across trials")
    digest, length = tapes.pop()
    if enabled != (length > 0):
        raise ValueError("recording mode mismatch")
    stats = {
        "recording": enabled,
        "setup_ns": distribution(r["setup_ns"] for r in runs),
        "first_step_ns": distribution(r["cold"] for r in runs),
        "warm_step_ns": distribution(t for r in runs for t in r["warm"]),
        "verified_steps_per_second": round(len(runs) * N * 1e9 / sum(r["elapsed_ns"] for r in runs), 2),
        "median_memory_bytes": {
            stage: {key: statistics.median(r[stage][i] for r in runs)
                    for i, key in enumerate(("ri_phys_footprint", "rss"))}
            for stage in ("start", "live")
        },
        "sha256_per_run": hashes.pop(),
    }
    if enabled:
        stats.update(tape_bytes=length, tape_sha256=digest, events=(N + 1) * 5,
                     export_ns=distribution(r["export_ns"] for r in runs))
    return stats


if __name__ == "__main__":
    before = measure(False)
    after = measure(True)
    expected = hashlib.sha256(b"".join(i.to_bytes(8, "little") for i in range(N + 1)))
    save("DET-05", __file__, before, after, [
        {"name": "Guest output", "passed": before["sha256_per_run"] == after["sha256_per_run"] == expected.hexdigest(),
         "detail": "Independent hash of every 8-byte value read back by the kernel, including the cold step."},
        {"name": "Repeatable recording", "passed": after["tape_bytes"] > 0,
         "detail": "Five identical exports. Each decoded step matches input, output, delta and both syscall completions."},
    ], "Five fresh processes per mode on the same WLK pipe. Each timed step copies 8 bytes through write "
       "and read, checks both results and reads guest memory. The recorder appends both syscall pairs "
       "and the permitted input, output and state change. Throughput includes hashing. Tape export is timed "
       "separately and decoded afterward. Memory samples precede setup and export. Compression is not tracked.")
