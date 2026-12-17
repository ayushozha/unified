"""Measure copying vs. private images on a fully touched set of live heaps."""

import hashlib
import json
import re
import subprocess
from statistics import median

from linux_guest import guest
from measure import ROOT, distribution, save, step_summary

TEST = "cow_memory::linux::measurement::measure_image_sharing"
HEAP_BYTES = 4 * 1024 * 1024


def executable():
    build = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "-p",
            "wasmer-vm",
            "--lib",
            "--target",
            "aarch64-unknown-linux-gnu",
            "--locked",
            "--release",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT / "vendor/wasmer-engine",
        check=True,
        capture_output=True,
        text=True,
        timeout=1800,
    )
    items = (json.loads(line) for line in build.stdout.splitlines())
    [exe] = [
        obj["executable"]
        for obj in items
        if obj.get("executable") and obj["target"]["name"] == "wasmer_vm" and obj["profile"]["test"]
    ]
    return exe


def run(exe, mode):
    if mode not in ("copy", "private", "dirty"):
        raise ValueError("unknown image mode")
    command = f"UNIFIED_IMAGE_MODE={mode} /probe --ignored --exact {TEST} --nocapture --test-threads=1"
    output, host, events = guest(exe, command, markers=("IMAGE_START ", "IMAGE_STANDBY ", "IMAGE_LIVE "))
    if "test result: ok. 1 passed" not in output:
        raise ValueError(output[-600:])

    def fields(name, count):
        rows = re.findall(rf"IMAGE_{name} (\[.*?\])$", output, re.MULTILINE)
        fields = [x for row in rows for x in json.loads(row)]
        if len(fields) != count or any(type(x) is not int or x <= 0 for x in fields if name != "META"):
            raise ValueError(f"invalid {name} series of length {len(fields)}")
        return fields

    setup, page, size, digest = fields("META", 4)
    if size != HEAP_BYTES or page <= 0 or size % page or setup <= 0:
        raise ValueError("unexpected guest geometry")
    expected = bytearray([0x5A]) * size
    expected[::page] = bytes(i % 256 for i in range(size // page))
    if digest.lower() != hashlib.sha256(expected).hexdigest():
        raise ValueError("image bytes differ")
    steps = fields("STEP", 10001)
    [kernel] = [line for line in output.splitlines() if line.startswith("Linux ")]
    return {
        "start": host["IMAGE_START "],
        "standby": host["IMAGE_STANDBY "],
        "live": host["IMAGE_LIVE "],
        "events": events,
        "setup_ns": setup,
        "fork": fields("FORK", 32),
        "reset": fields("RESET", 10001),
        "cold": steps[0],
        "warm": steps[1:],
        "elapsed_ns": sum(steps[1:]),
        "walk": fields("WALK", 1001),
        "guest_start": fields("START", 3),
        "guest_standby": fields("STANDBY", 3),
        "guest_live": fields("LIVE", 3),
        "page": page,
        "sha256": digest,
        "kernel": kernel,
    }


def summary(runs):
    result = step_summary(runs)
    for key in ("fork", "reset", "walk"):
        result[key + "_ns"] = distribution(t for run in runs for t in run[key])
    result["walk_steps_per_second"] = round(
        sum(len(r["walk"]) for r in runs) * 1e9 / sum(sum(r["walk"]) for r in runs), 2
    )
    result["linux_kib"] = [
        {
            key: dict(zip(("rss", "pss", "private_dirty"), run["guest_" + key], strict=True))
            for key in ("start", "standby", "live")
        }
        for run in runs
    ]
    result["median_memory_bytes"]["standby"] = {
        key: median(r["standby"][i] for r in runs) for i, key in enumerate(("ri_phys_footprint", "rss"))
    }
    result["host_page_events"] = [run["events"] for run in runs]
    result["kernel"] = runs[0]["kernel"]
    result["linux_page_bytes"] = runs[0]["page"]
    result["sha256"] = runs[0]["sha256"]
    return result


def compare(control, candidate):
    exe = executable()
    before, after = [], []
    for mode in (control, candidate, candidate, control):
        trial = run(exe, mode)
        (before if mode == control else after).append(trial)
        print(mode, trial["guest_live"], trial["events"], flush=True)
    trials = before + after
    checks = [
        {
            "name": "Image parity",
            "passed": len({(r["sha256"], r["kernel"], r["page"]) for r in trials}) == 1,
            "detail": "Independent SHA-256 on all bytes before writes, after first reset and after 11,002 more updates per run. All parent and sibling hashes must match.",
        },
        {
            "name": "Host readings",
            "passed": min(n for r in trials for stage in ("start", "standby", "live") for n in r[stage]) > 0,
            "detail": "Each start, standby and live marker samples the whole hypervisor process on macOS, in bytes.",
        },
    ]
    return before, after, checks


def main():
    before, after, checks = compare("copy", "private")
    checks.append(
        {
            "name": "Live private pages",
            "passed": max(r["guest_live"][1] for r in after) < min(r["guest_live"][1] for r in before),
            "detail": "Every guest holds 32 fully read 4 MiB copies with three distinct pages changed per copy. Compare proportional memory inside Linux.",
        }
    )
    save(
        "CHK-12a",
        __file__,
        summary(before),
        summary(after),
        checks,
        "Fresh 2-vCPU, 1 GiB ARM Linux guests under HVF on the same Mac, run in copy/private/private/copy order. Capture a 4 MiB heap and create 32 branches. Hold all pages resident. Measure reset alone, and three writes + reset + three checks per step, rotating branches. The final 1,001 cycles per guest also read one byte of every page. Guest counters from smaps_rollup, host from proc_pid_rusage at serial markers. No boot, serial output or hashing in warm samples. This isolates the engine memory operation, not whole requests.",
        capability="CHK-12",
    )


if __name__ == "__main__":
    main()
