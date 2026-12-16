"""Compare fresh compilation to creating new branches from a warm Rust program."""

import hashlib

from measure import save, step_summary, trial


def run(reuse):
    rows = [trial("wasmer-world", "measure_create", integration="measure",
                  WORLD_REUSE="1" if reuse else None) for _ in range(5)]
    if any(row["reuse"] != reuse or len(row["warm"]) != 256 or
           min(*row["start"], *row["live"], row["elapsed_ns"]) <= 0 for row in rows):
        raise ValueError("incomplete measurements")
    return dict(step_summary(rows), sha256=sorted({bytes(r["sha256"]).hex() for r in rows}))


if __name__ == "__main__":
    cold, warm = run(False), run(True)
    expected = hashlib.sha256(b"".join(i.to_bytes(4, "little") for i in range(1, 258))).hexdigest()
    save("SDK-02", __file__, cold, warm, [
        {"name": "Independent guest state",
         "passed": cold["sha256"] == warm["sha256"] == [expected],
         "detail": f"All cold and reused worlds matched the ordered output digest {expected}."}
    ], "Five fresh processes per mode. For each of 257 calls compile and instantiate anew or "
       "reuse one compiled program and create an independent branch. Both paths call the same "
       "metered Wasm export and commit a snapshot. Reusable setup includes the initial compile. "
       "The first call is reported separately. Throughput includes output checks and hashing. "
       "Measure process footprint and RSS before setup and after all calls. Compression is not tracked.")
