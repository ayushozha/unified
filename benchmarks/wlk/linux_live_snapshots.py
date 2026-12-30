"""Hold private CPython and SQLite state through three consecutive Linux saves."""

import hashlib
import json
import os
import shutil
import tempfile
from pathlib import Path
from statistics import median

from linux_guest import guest, test_executable
from linux_python_forks import OmniWorldEnv
from measure import save
from omni_trial import ENGINE

TEST = "live_load::tests::measure_density"
WORKERS = 2
SMALL = 32
OFFSETS = (0, 3, 6)
ACTIONS = 8
PHASES = ("restore", "step", "save", "complete")


def expected(worlds):
    # Run a completely independent host interpreter and database per action.
    hashes = []
    for lane in range(ACTIONS):
        with tempfile.TemporaryDirectory() as root:
            env = OmniWorldEnv(root, 20261215, False, 1200)
            try:
                for offset in OFFSETS:
                    env.step((lane + offset) % ACTIONS)
                if not env.con.in_transaction:
                    raise ValueError("closed reference transaction")
                hashes.append(env.state_fingerprint())
            finally:
                env.con.close()
    if len(set(hashes)) != ACTIONS or worlds % (WORKERS * ACTIONS):
        raise ValueError("incomplete reference")
    return hashlib.sha256(("".join(hashes) * (worlds // ACTIONS)).encode()).hexdigest()


def trial(exe, fixtures, worlds):
    if worlds not in (SMALL, 256, 1024, 4096):
        raise ValueError("unsupported size")
    command = (
        f"UNIFIED_WORKERS={WORKERS} UNIFIED_WORLDS={worlds} UNIFIED_OMNI_FIXTURES=/fixtures "
        f"RAYON_NUM_THREADS={WORKERS} /probe --ignored --exact {TEST} --test-threads=1 --nocapture"
    )
    output, _, events = guest(exe, command, markers=[], timeout=900, fixtures=fixtures, ram_mib=2560)
    if "test result: ok. 1 passed" not in output or output.count("LIVE_DENSITY ") != 1:
        raise ValueError(output[-900:])
    row = json.loads(output.split("LIVE_DENSITY ", 1)[1].splitlines()[0])
    stages = [row["baseline"], row["standby"], *row["active"], row["released"]]
    samples = row["linux_backing"]
    if (
        row["worlds"] != worlds
        or row["workers"] != WORKERS
        or row["verified"] != worlds * len(OFFSETS)
        or len(row["active"]) != len(OFFSETS)
        or len(row["wall_ns"]) != len(OFFSETS)
        or len(samples) != len(stages)
        or row.get("arrivals")
        or min(row["fork_ns"], *row["wall_ns"]) <= 0
        or any(not 0 < pss <= rss for pss, rss in stages)
        or any(s["anonymous"] <= 0 or s["allocated"] < 0 or s["images"] < 0 for s in samples)
        or any(row[k]["n"] != row["verified"] for k in PHASES)
        or any(row[k]["p95"] is None or (worlds > SMALL and row[k]["p99"] is None) for k in PHASES)
        or row["sha256"] != expected(worlds)
    ):
        raise ValueError(f"incomplete or divergent trial: {row}")

    # File pages can have no PTE after being saved. Include their once-per-file
    # block count and exclude all file-backed pages from anonymous memory.
    def cost(s):
        return s["allocated"] + s["anonymous"]

    row["active_bytes_per_world"] = round((cost(samples[-2]) - cost(samples[0])) / worlds, 2)
    row["pss_bytes_per_world"] = round((stages[-2][0] - stages[0][0]) / worlds, 2)
    row["verified_steps_per_second"] = round(row["verified"] * 1e9 / sum(row["wall_ns"]), 2)
    row["host_page_events"] = events
    return row


def summary(rows, exe):
    return {
        "binary_sha256": hashlib.sha256(Path(exe).read_bytes()).hexdigest(),
        "verified_steps_per_second": round(
            sum(r["verified"] for r in rows) * 1e9 / sum(sum(r["wall_ns"]) for r in rows), 2
        ),
        "active_bytes_per_world": median(r["active_bytes_per_world"] for r in rows),
        "pss_bytes_per_world": median(r["pss_bytes_per_world"] for r in rows),
        "median_trial_p50_ns": {k: median(r[k]["p50"] for r in rows) for k in PHASES},
        "worst_trial_p95_ns": {k: max(r[k]["p95"] for r in rows) for k in PHASES},
        "trials": rows,
    }


def stage(fixtures):
    src = Path(os.environ["UNIFIED_OMNI_FIXTURES"])
    shutil.copyfile(src / "python313_unmodified.wasm", fixtures / "python313_unmodified.wasm")
    shutil.copytree(src / "python313-rootfs", fixtures / "python313-rootfs", symlinks=True)


def increase(exe, fixtures, rows):
    # Bound the next step using observed growth and leave room in the 2.5 GiB
    # VM for kernel page tables, interpreter startup, the initrd and reclaim.
    observed = max(r["active_bytes_per_world"] for r in rows)
    trials = []
    for count in (256, 1024, 4096):
        if observed <= 0 or count * observed > 1400 * 1024**2:
            break
        row = trial(exe, fixtures, count)
        trials.append(row)
        print(
            "scale",
            count,
            row["active_bytes_per_world"],
            row["verified_steps_per_second"],
            row["linux_backing"],
            flush=True,
        )
        observed = max(observed, row["active_bytes_per_world"])
    return trials


def main():
    reference = Path(os.environ["UNIFIED_LINUX_REFERENCE"])
    current = Path(test_executable(ENGINE, "wasmer8-omniworld", binary=True))
    if reference.read_bytes() == current.read_bytes():
        raise ValueError("use the unmodified engine as reference")
    before, after = [], []
    with tempfile.TemporaryDirectory() as tmp:
        fixtures = Path(tmp)
        stage(fixtures)
        for exe in (reference, current, current, reference):
            row = trial(exe, fixtures, SMALL)
            (before if exe == reference else after).append(row)
            print(
                exe.name,
                row["verified_steps_per_second"],
                row["active_bytes_per_world"],
                row["linux_backing"],
                flush=True,
            )
        expanded = increase(current, fixtures, after)
    a, b = summary(before, reference), summary(after, current)
    b["additional_trials"] = expanded
    checks = [
        {
            "name": "All turns and final state",
            "passed": all(r["sha256"] == expected(r["worlds"]) for r in before + after + expanded),
            "detail": "Each trial verified every step, eight distinct trajectories, all final state digests and open SQLite transactions. Host Python independently reproduced the final ordered digests.",
        },
        {
            "name": "Shared storage after writes",
            "passed": all(
                sample["images"] == r["linux_backing"][0]["images"] > 0
                for r in after + expanded
                for sample in r["linux_backing"][1:]
            )
            and all(r["linux_backing"][-2]["images"] >= SMALL for r in before),
            "detail": "All candidate runs kept the original count of distinct snapshot files at every save and after release. Each comparison baseline retained at least one file per changed world.",
        },
        {
            "name": "Live storage",
            "passed": 0 < b["active_bytes_per_world"] < a["active_bytes_per_world"],
            "detail": "Compare the final increase from the worker baseline in anonymous PSS plus unique allocated image blocks.",
        },
    ]
    save(
        "CHK-12c",
        __file__,
        a,
        b,
        checks,
        "Isolated ARM64 Linux guests on macOS, 2 vCPUs, 2560 MiB. Alternate two binaries in ABBA order. "
        "Each guest holds 32 CPython and SQLite worlds on two workers for three turns including restore, action and save. "
        "Clock excludes boot and final verification. Active storage counts process anonymous PSS plus blocks of open snapshot files by inode. "
        "Keep guest PSS and RSS in bytes and system page activity separately. Percentiles describe per-trial samples. "
        "Additional candidate sizes are separate from the paired comparison. Stop before projected additional storage exceeds 1400 MiB.",
        capability=["CHK-12", "ENG-04"],
    )


if __name__ == "__main__":
    main()
