"""Test and measure the ACC-03 CPU governor in a Linux guest.

    python3.14 cpu_governor.py test arm64|x86_64
    lockf -k ~/.local/share/unified-ci/timing.lock python3.14 cpu_governor.py bench OUT.json

The guest is the SEC-22 one: a Debian 6.1 kernel with cgroup v2 and four CPUs,
no network and no host shares. ARM64 runs under Apple's hypervisor. x86-64 is
emulated, so it is used for tests only.
"""

import json
import os
import subprocess
import sys
from collections import defaultdict
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/security"))
from linux_guest import CI, boot, field  # noqa: E402

WLK = ROOT / "vendor/wasmer-next/wlk"
PACKAGE = "wlk-cpu-governor"
ARCHES = {
    "arm64": ("aarch64-unknown-linux-gnu", CI / "linux-arm64/link-aarch64"),
    "x86_64": ("x86_64-unknown-linux-gnu", CI / "linux/link-x86_64"),
}
MOUNT = "mkdir -p /cg && mount -t cgroup2 none /cg && echo +cpuset +cpu +memory > /cg/cgroup.subtree_control"
ROUNDS = 5


def build(arch, *kind):
    """Build static Linux programs and return their paths by target name."""
    triple, linker = ARCHES[arch]
    key = triple.upper().replace("-", "_")
    env = {
        **os.environ,
        f"CARGO_TARGET_{key}_LINKER": str(linker),
        f"CARGO_TARGET_{key}_RUSTFLAGS": "-C target-feature=+crt-static",
    }
    command = ["cargo", "+nightly", *kind, "-p", PACKAGE, "--release", "--locked", "-j", "4",
               "--target", triple, "--message-format=json"]
    lines = subprocess.run(command, cwd=WLK, env=env, check=True, stdout=subprocess.PIPE, text=True).stdout
    items = [json.loads(line) for line in lines.splitlines()]
    return {item["target"]["name"]: item["executable"] for item in items if item.get("executable")}


def test(arch):
    tests = build(arch, "test", "--no-run", "--test", "cgroup_guest")["cgroup_guest"]
    daemon = build(arch, "build", "--bin", "wasmer-rolloutd")["wasmer-rolloutd"]
    run = "/tests --test-threads=1 --ignored"
    options = "--reserved-cpus 0-1 --system-cores 0 --memory-reserve-mib 256 --world-memory-mib 16"
    command = f"""{MOUNT} && {run} --skip offline --skip hog && mkdir /cg/job &&
{{ timeout 3 /rolloutd run --pool /cg/daemon --guard /cg/job --interval-ms 200 {options} > /out
echo "DAEMON $(cat /out)"
echo "DAEMON_CPUS $(cat /cg/daemon/cpuset.cpus.effective)"
{run} offline; }}"""
    output = boot(arch, command, files={"tests": tests, "rolloutd": daemon}, cpus=4)
    print(output)
    plans = [json.loads(line) for line in field(output, "DAEMON ")]
    ok = "IMAGE_EXIT=0" in output and field(output, "DAEMON_CPUS ") == ["2-3"]
    if not ok or [plan["cpus"] for plan in plans] != ["2-3"]:
        raise SystemExit("guest tests failed")


def percentiles(values):
    values = sorted(values)
    at = lambda q: values[max(1, -(-len(values) * q // 100)) - 1]  # noqa: E731
    return {"n": len(values), "p50_ns": at(50), "p95_ns": at(95), "p99_ns": at(99), "max_ns": values[-1]}


def load():
    return os.getloadavg()[0]


def bench(result):
    example = ["--example", "governor_bench"]
    native = subprocess.run(["cargo", "+nightly", "build", "-p", PACKAGE, "--release", "--locked", "-j", "4",
                             *example, "--message-format=json"], cwd=WLK, check=True, stdout=subprocess.PIPE,
                            text=True).stdout
    [planner] = [item["executable"] for item in map(json.loads, native.splitlines()) if item.get("executable")]
    guest = build("arm64", "build", *example)["governor_bench"]

    data = {"rounds": ROUNDS, "load_1m_before": load()}
    runs = [subprocess.run(["/usr/bin/time", "-l", planner, "planner"], check=True, capture_output=True, text=True)
            for _ in range(ROUNDS)]
    data["planner"] = [json.loads(run.stdout) for run in runs]
    usage = [{line.strip().split(maxsplit=1)[1]: int(line.split()[0]) for line in run.stderr.splitlines()
              if line.strip().endswith(("resident set size", "peak memory footprint"))} for run in runs]
    data["planner_memory"] = {
        "max_rss_bytes": median(u["maximum resident set size"] for u in usage),
        "ri_phys_footprint_peak_bytes": median(u["peak memory footprint"] for u in usage),
    }
    output = boot("arm64", f"{MOUNT} && /bench ticks && /bench contend {ROUNDS}",
                  files={"bench": guest}, cpus=4)
    data["load_1m_after"] = load()
    if "IMAGE_EXIT=0" not in output:
        raise SystemExit(output[-3000:])
    data["guest"] = field(output, "GUEST_KERNEL")[0]
    data["tick"] = {t["case"]: t["time"] for t in map(json.loads, field(output, "TICKS "))}
    data["governor_peak_rss"] = field(output, "GOVERNOR_VmHWM:")[0]

    cases = defaultdict(list)
    for case in map(json.loads, field(output, "CASE ")):
        cases[case["work"], case["guard"]].append(case)
    data["contention"] = {}
    for (work, guard), rows in cases.items():
        row = {"pool_rounds_per_s": median(r["pool"] for r in rows)}
        if work == "wake":
            row["lateness"] = percentiles([late for r in rows for late in r["train"]])
            row["p99_ns_per_round"] = [percentiles(r["train"])["p99_ns"] for r in rows]
        else:
            row["train_rounds_per_s"] = median(r["train"] for r in rows)
            row["train_per_round"] = [r["train"] for r in rows]
            alone = {r["round"]: r["train"] for r in cases[work, "alone"]}
            row["train_vs_alone"] = median(r["train"] / alone[r["round"]] for r in rows)
        data["contention"].setdefault(work, {})[guard] = row
    result.write_text(json.dumps(data, indent=2) + "\n")
    print(json.dumps(data, indent=2))


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["test", arch] if arch in ARCHES:
            test(arch)
        case ["bench", path]:
            bench(Path(path))
        case _:
            raise SystemExit(__doc__)
