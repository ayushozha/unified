"""Boot real CPython, retain eight divergent SQLite worlds and verify each reset."""

import hashlib
import json
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path
from statistics import median

from linux_guest import guest, test_executable
from measure import distribution, save, step_summary
from omni_trial import ENGINE

sys.path.insert(0, str(ENGINE.parent))
from fork_probe import fork_state
from omniworld_core import OmniWorldEnv

TEST = "py_vm::linux_forks::python_and_sqlite"
COUNT = 5001
ACTIONS = 8
STAGES = ("start", "standby", "live", "released")
METRICS = ("ri_phys_footprint", "rss")


def reference():
    hashes = []
    with tempfile.TemporaryDirectory() as root:
        for action in range(ACTIONS):
            world = OmniWorldEnv(root, 20261215, False, 1200)
            try:
                world.step(action)
                hashes.append(fork_state(world))
            finally:
                world.con.close()
    if len(set(hashes)) != ACTIONS:
        raise ValueError("actions did not diverge")
    return hashes


def run(exe, fixtures, mode, expected):
    if mode not in ("blank", "image"):
        raise ValueError(mode)
    command = f"UNIFIED_OMNI_FIXTURES=/fixtures UNIFIED_FORK_MODE={mode} RAYON_NUM_THREADS=2 /probe --exact {TEST} --ignored --nocapture --test-threads=1"
    markers = {stage: f"FORK_{stage.upper()} " for stage in STAGES}
    output, host, events = guest(
        exe, command, markers=markers.values(), timeout=900, fixtures=fixtures, ram_mib=2560
    )
    if "test result: ok. 1 passed" not in output:
        raise ValueError(output[-900:])

    def rows(marker):
        return [json.loads(line) for line in re.findall(rf"{marker}(\[.*?\])$", output, re.MULTILINE)]

    def series(label):
        values = [t for part in rows("FORK_" + label + " ") for t in part]
        if len(values) != COUNT or min(values) <= 0:
            raise ValueError(f"invalid {label} samples")
        return values

    [(setup, capture, size, forks, hashes, trace, wasm)] = rows("FORK_META ")
    if len(forks) != ACTIONS or min(*forks, capture, setup, size) <= 0:
        raise ValueError("incomplete setup")
    if hashes != expected:
        raise ValueError(f"guest and reference hashes differ: {hashes} vs {expected}")
    control = hashlib.sha256()
    for i in range(COUNT):
        control.update(expected[(i % ACTIONS + 1 + i // ACTIONS) % ACTIONS].encode())
    if (
        trace != control.hexdigest()
        or wasm != hashlib.sha256((fixtures / "python313_unmodified.wasm").read_bytes()).hexdigest()
    ):
        raise ValueError("replay or interpreter digest mismatch")
    values = series("STEP")
    resets = series("RESET")
    if any(step < reset for step, reset in zip(values, resets, strict=True)):
        raise ValueError("step cannot be shorter than reset")
    proc = {}
    host_bytes = {}
    for key, marker in markers.items():
        [(pss, rss)] = rows(marker)
        if not 0 < pss <= rss or min(host[marker]) <= 0:
            raise ValueError(f"invalid readings at {key}")
        proc[key] = {"pss": pss, "rss": rss}
        host_bytes[key] = host[marker]
    return {
        **host_bytes,
        "guest": proc,
        "setup_ns": setup,
        "cold": values[0],
        "warm": values[1:],
        "elapsed_ns": sum(values[1:]),
        "reset": resets,
        "fork": forks,
        "capture_ns": capture,
        "size": size,
        "trace": trace,
        "wasm": wasm,
        "events": events,
    }


def summary(runs):
    metrics = step_summary(runs)
    for stage in STAGES:
        metrics["median_memory_bytes"][stage] = {
            k: median(r[stage][i] for r in runs) for i, k in enumerate(METRICS)
        }
    for kind in ("reset", "fork"):
        metrics[kind + "_ns"] = distribution(t for r in runs for t in r[kind])
    metrics["capture_ns"] = distribution(r["capture_ns"] for r in runs)
    metrics["guest_memory_bytes"] = [r["guest"] for r in runs]
    metrics["guest_extra_pss_per_branch_bytes"] = {
        k: median((r["guest"][k]["pss"] - r["guest"]["start"]["pss"]) / ACTIONS for r in runs)
        for k in ("standby", "live")
    }
    metrics["host_page_events"] = [r["events"] for r in runs]
    metrics["verified_results_per_run"] = COUNT
    metrics["heap_bytes"] = runs[0]["size"]
    metrics["sha256"] = runs[0]["trace"]
    metrics["python_wasm_sha256"] = runs[0]["wasm"]
    return metrics


def reclaim(exe, fixtures, expected):
    name = TEST.rsplit("::", 1)[0] + "::reclaim_repeated_forks"
    command = f"UNIFIED_OMNI_FIXTURES=/fixtures RAYON_NUM_THREADS=2 /probe --exact {name} --ignored --nocapture --test-threads=1"
    output, _, events = guest(exe, command, markers=[], timeout=350, fixtures=fixtures, ram_mib=2560)
    if "test result: ok. 1 passed" not in output:
        raise ValueError(output[-900:])

    def rows(marker):
        return [
            json.loads(line.split(marker + " ", 1)[1]) for line in output.splitlines() if marker + " " in line
        ]

    def one(marker):
        [item] = rows(marker)
        return item

    cycles = rows("FORK_CYCLE")
    if (
        one("FORK_HASHES") != expected
        or [r[0] for r in cycles] != list(range(32))
        or len({tuple(r[3:]) for r in cycles}) != 1
    ):
        raise ValueError("child state, repetition count or slot accounting changed")
    result = {
        "initial": one("FORK_BEFORE_CYCLES"),
        "live": [r[1] for r in cycles],
        "released": [r[2] for r in cycles],
        "capacity": cycles[0][3],
        "live_objects": cycles[0][4],
        "before_trim": one("FORK_BEFORE_TRIM"),
        "after_trim": one("FORK_AFTER_TRIM"),
        "host_events": events,
    }
    for pss, rss in [
        result["initial"],
        *result["live"],
        *result["released"],
        result["before_trim"],
        result["after_trim"],
    ]:
        if not 0 < pss <= rss:
            raise ValueError("invalid cycle memory sample")
    return result


def main():
    exe = test_executable(ENGINE, "wasmer8-omniworld", binary=True)
    expected = reference()
    source = Path(os.environ["UNIFIED_OMNI_FIXTURES"])
    before, after = [], []
    with tempfile.TemporaryDirectory() as folder:
        fixtures = Path(folder)
        shutil.copyfile(source / "python313_unmodified.wasm", fixtures / "python313_unmodified.wasm")
        shutil.copytree(source / "python313-rootfs", fixtures / "python313-rootfs", symlinks=True)
        for mode in ("blank", "image", "image", "blank"):
            result = run(exe, fixtures, mode, expected)
            (before if mode == "blank" else after).append(result)
            print(mode, result["guest"], result["events"], flush=True)
        recycling = [reclaim(exe, fixtures, expected) for _ in range(3)]
    trials = before + after
    checks = [
        {
            "name": "Restored state",
            "passed": len({(r["trace"], r["wasm"], r["size"]) for r in trials}) == 1,
            "detail": "Each live turn matched the unforked guest. Cross-check SHA-256 for the complete SQLite dump, generator output, RNG state, observation vector and two virtual files in independent native Python. All eight actions must differ.",
        },
        {
            "name": "Repeated release",
            "passed": sum(len(r["released"]) for r in recycling) == 96,
            "detail": "Each cycle compared all eight child states with native Python, required the parent's state to match and checked live object counts, table use and capacity. The final glibc trim is a separate diagnostic.",
        },
        {
            "name": "Live allocation",
            "passed": all(len(r["fork"]) == ACTIONS for r in trials),
            "detail": "Check every byte against the saved heap before mutation. Each guest must reclaim every additional instance and leave the parent unchanged.",
        },
    ]
    save(
        "CHK-12b",
        __file__,
        summary(before),
        {**summary(after), "recycling": recycling},
        checks,
        "Fresh 2.5 GiB, two-vCPU ARM Linux guests running Cranelift under HVF in blank, image, image, blank order. Boot unmodified Python and SQLite with a new artifact cache. Compare the previous blank allocation and current public fork. Hold eight independent instances and rotate actions after each reset. Warm step covers the complete world rewind plus one active Python step. Additional digest validation follows outside the timer. Guest PSS is proportional set size. Host footprint and RSS cover QEMU. First launch, capture and fork are separate costs. Three further guests run 32 groups of eight branches each and sample [PSS, RSS] in bytes. Trim unused glibc pages once after the last group. These diagnostic runs are separate from the timed samples. No competitor or production host in this measurement.",
        capability=["ENG-04", "CHK-12", "ENG-13"],
    )


if __name__ == "__main__":
    main()
