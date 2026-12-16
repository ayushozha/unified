"""Check exact and histogram ranks against the same native guest."""

import subprocess
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

from measure import distribution, save
from world_cli import BINARY, MODULE, REPEATS, WORKSPACE, digest, execute

COUNT = 10_000


def measure(source):
    rows = [execute(source, steps=COUNT) for _ in range(REPEATS)]
    for row, _, _ in rows:
        hdr = row["latency_hdr"]
        if hdr["n"] != COUNT or hdr["unit"] != "ns":
            raise ValueError("incorrect count or duration unit")
        for name in ("p50", "p95", "p99", "p99.9", "p99.99"):
            exact = row["rewind_step_ns"][name.replace(".", "_")]
            if not exact <= hdr[name] <= min(hdr["max"], exact * 1.001):
                raise ValueError(f"bad estimate for {name}")
    return {
        "sha256": sorted({digest(row["result"]) for row, _, _ in rows}),
        "last_step_hdr": rows[-1][0]["latency_hdr"],
        "median_sampled_peak_bytes": {
            name: median(peak[i] for _, peak, _ in rows)
            for i, name in enumerate(("ri_phys_footprint", "rss"))
        },
        "process_ns": distribution(t for _, _, t in rows),
        "median_steps_per_second": median(row["steps_per_second"] for row, _, _ in rows),
    }


def main():
    subprocess.run(
        ["cargo", "+nightly", "build", "--locked", "-p", "wasmer-cli", "--bin", "wasmer"],
        cwd=WORKSPACE,
        check=True,
    )
    with TemporaryDirectory() as folder:
        path = Path(folder) / "base.wchk"
        subprocess.run([BINARY, "world", "snapshot", MODULE, path, "--seed", "42"], check=True)
        before = measure(["--seed", "42"])
        after = measure(["--restore", path])
    expected = digest({"observation": 43, "reward": 1.0, "terminated": False, "truncated": False, "step": 1})
    save(
        "RT-15e",
        __file__,
        before,
        after,
        [
            {
                "name": "Guest and rank checks",
                "passed": before["sha256"] == after["sha256"] == [expected],
                "detail": f"Both paths verified {COUNT * REPEATS} steps. All five estimates were checked against exact ranks from the same samples.",
            }
        ],
        "Compare seeded and restored runs of the same debug CLI. Use seven new processes per path with 10,000 verified rewinds each. The last_step_hdr field holds the final run on each path. Process timing includes setup. Sample each child's physical footprint and RSS every two milliseconds. Short peaks may be missed. Compression is unknown.",
        capability="RT-15",
    )


if __name__ == "__main__":
    main()
