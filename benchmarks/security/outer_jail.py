"""SEC-22: prove and price the Linux outer jail in disposable Linux guests.

Builds static Linux binaries on this Mac, then boots network-free guests:

1. ARM64: unit tests, the escape matrix as root and as uid 65534, and the
   time `apply()` takes in fresh processes.
2. ARM64 booted without Landlock: strict mode must refuse, best effort must
   keep the system call filter.
3. x86-64 (emulated): unit tests and the escape matrix, for the second
   system call table. No timing is taken there.
4. ARM64 workloads, unjailed (A) and jailed (B) in A B B A order: Cranelift
   JIT, artifact cache, file I/O, copy-on-write fork and rewind, then the
   WASIX CPython and SQLite ChronoLab worker.

Needs the cross linkers and guest images in ~/.local/share/unified-ci and
UNIFIED_OMNI_FIXTURES pointing at the prepared CPython fixtures. Build output
goes to CARGO_TARGET_DIR when set.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import linux_guest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/wlk"))
sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from measure import distribution, save  # noqa: E402

CI = Path.home() / ".local/share/unified-ci"
JAIL = ROOT / "vendor/wasmer-engine/lib/outer-jail"
ENGINE = ROOT / "benchmarks/omniworld/engine"
FORGE = ROOT / "benchmarks/forge-1m/guest/forge_arm.wasm"
LINKERS = {
    "aarch64-unknown-linux-gnu": CI / "linux-arm64/link-aarch64",
    "x86_64-unknown-linux-gnu": CI / "linux/link-x86_64",
}
COMMANDS = (
    "<python>reconcile()</python>",
    "<python>settle()</python>",
    "<sql>SELECT COUNT(*) FROM orders</sql>",
    "<submit/>",
)
EPISODES = 32
ORDER = ("nojail", "jail", "jail", "nojail")
APPLY_PROCESSES = 200
WORKER_ENV = "UNIFIED_OMNI_FIXTURES=/fixtures UNIFIED_OMNI_SCRATCH=/scratch RAYON_NUM_THREADS=2"


def build(folder, target, *args):
    """Build static release binaries and return {target name: executable}."""
    key = target.upper().replace("-", "_")
    linker = os.environ.get(f"CARGO_TARGET_{key}_LINKER") or str(LINKERS[target])
    env = {
        **os.environ,
        f"CARGO_TARGET_{key}_LINKER": linker,
        f"CC_{target.replace('-', '_')}": linker,
        "RUSTFLAGS": "-C target-feature=+crt-static",
    }
    out = subprocess.run(
        ["cargo", "+nightly", *args, "--locked", "--release", "--target", target,
         "--message-format=json-render-diagnostics"],
        cwd=folder, env=env, check=True, text=True, stdout=subprocess.PIPE,
    ).stdout
    rows = [json.loads(line) for line in out.splitlines() if line.startswith("{")]
    return {r["target"]["name"]: r["executable"] for r in rows if r.get("executable")}


def rows(output, prefix):
    return [json.loads(text) for text in linux_guest.field(output, prefix)]


def matrix(arch, tests, *, latency=0):
    command = (
        "/sec/unit --test-threads=1 2>&1 | tail -3; "
        f"OUTER_JAIL_LATENCY={latency} /sec/matrix; echo ROOT_EXIT=$?; "
        "OUTER_JAIL_DROP_TO=65534 /sec/matrix; echo USER_EXIT=$?"
    )
    output = linux_guest.boot(
        arch, command, timeout=1800,
        files={"sec/unit": tests["wasmer_outer_jail"], "sec/matrix": tests["jail_matrix"]},
    )
    summaries = rows(output, "MATRIX_SUMMARY")
    result = {
        "kernel": linux_guest.field(output, "GUEST_KERNEL")[0],
        "lsm": linux_guest.field(output, "GUEST_LSM")[0],
        "unit_tests": next((line for line in output.splitlines() if line.startswith("test result:")), ""),
        "summaries": summaries,
        "rows": rows(output, "MATRIX_ROW"),
        "exits": linux_guest.field(output, "ROOT_EXIT=") + linux_guest.field(output, "USER_EXIT="),
    }
    result["passed"] = (
        "ok. 15 passed; 0 failed" in result["unit_tests"]
        and result["exits"] == ["0", "0"]
        and [s["uid"] for s in summaries] == [0, 65534]
        and all(s["failures"] == 0 and s["escapes"] == s["blocked"] > 40 and s["controls"] == s["controls_ok"]
                for s in summaries)
        and all(row["passed"] is True for row in result["rows"])
    )
    apply_ns = [n for text in linux_guest.field(output, "LATENCY_NS") for n in json.loads(text)]
    return result, apply_ns


def without_landlock(tests):
    command = (
        "OUTER_JAIL_NO_LANDLOCK=1 /sec/matrix; echo ROOT_EXIT=$?; "
        "OUTER_JAIL_NO_LANDLOCK=1 OUTER_JAIL_DROP_TO=65534 /sec/matrix; echo USER_EXIT=$?"
    )
    output = linux_guest.boot("arm64", command, files={"sec/matrix": tests["jail_matrix"]}, landlock=False)
    found = rows(output, "MATRIX_ROW")
    passed = (
        "landlock" not in linux_guest.field(output, "GUEST_LSM")[0]
        and len(found) == 4
        and all(row["passed"] is True for row in found)
        and sum(row["observed"] == "refused LandlockUnavailable" for row in found) == 2
        and sum(row.get("seccomp_still_kills_execve") is True for row in found) == 2
    )
    return {"lsm": linux_guest.field(output, "GUEST_LSM")[0], "rows": found, "passed": passed}


def sections(output, prefix):
    """Split a guest log into (mode, {name: [json, ...]}) per `== mode` marker."""
    runs = []
    for line in output.splitlines():
        if line.startswith("== "):
            runs.append((line[3:].strip(), {}))
        elif runs and line.startswith(prefix):
            name, text = line[len(prefix):].split(" ", 1)
            runs[-1][1].setdefault(name, []).append(json.loads(text))
    return runs


def workloads(worker):
    command = "mkdir -p /bench; cp /in/forge_arm.wasm /bench/; " + "".join(
        f"echo == {mode}; /w --sec22-bench /bench {mode}; echo RUN_EXIT=$?; " for mode in ORDER * 2
    )
    output = linux_guest.boot("arm64", command, files={"w": worker, "in/forge_arm.wasm": FORGE}, timeout=900)
    runs = sections(output, "SEC22_")
    if [mode for mode, _ in runs] != list(ORDER * 2) or linux_guest.field(output, "RUN_EXIT=") != ["0"] * 8:
        raise RuntimeError(output[-3000:])
    return runs


def script():
    from chronolab_scenarios import scenario
    from chronolab_sources import sources

    def line(name, arg=None):
        return json.dumps([name, arg], ensure_ascii=False, allow_nan=False, separators=(",", ":"))

    case = scenario("train", 0)
    lines = [line("stats"), line("open", {"settings": case.settings(), "files": sources(case)}), line("save", 0)]
    for episode in range(EPISODES):
        lines.append(line("restore", 0))
        lines += [line("turn", command) for command in COMMANDS]
        if episode in (0, EPISODES - 1):
            lines.append(line("grade"))
    return "\n".join([*lines, line("drop", 0), line("stats")]) + "\n"


def python_worker(worker, folder):
    fixtures = Path(os.environ["UNIFIED_OMNI_FIXTURES"]).resolve(strict=True)
    commands = Path(folder) / "script.jsonl"
    commands.write_text(script())
    command = "mkdir -p /scratch; chmod 700 /scratch; " + "".join(
        f"echo == {mode}; {WORKER_ENV} /w --sec22-drive /in/script.jsonl {mode}; echo RUN_EXIT=$?; " for mode in ORDER
    )
    output = linux_guest.boot(
        "arm64", command, ram_mib=3000, timeout=2400,
        files={"w": worker, "in/script.jsonl": commands,
               "fixtures/python313_unmodified.wasm": (fixtures / "python313_unmodified.wasm").resolve(strict=True)},
        trees={f"fixtures/{name}": (fixtures / name).resolve(strict=True)
               for name in ("python313-rootfs", "chronolab-wheels", "testing-wheels")},
    )
    runs = sections(output, "SEC22_")
    if [mode for mode, _ in runs] != list(ORDER) or linux_guest.field(output, "RUN_EXIT=") != ["0"] * 4:
        raise RuntimeError(output[-3000:])
    jailed_lines = sum("ChronoLab worker jailed: Landlock ABI" in line for line in output.splitlines())
    return runs, jailed_lines


def summary(mode, bench, worker, apply_ns):
    """Metrics for one side. `mode` is "nojail" (baseline) or "jail" (candidate)."""
    mine = [data for m, data in bench if m == mode]
    turns = [data["WORKER"][0] for m, data in worker if m == mode]

    def all_of(name, key):
        return [value for data in mine for value in data[name][0][key]]

    def memory(stage):
        found = [m for data in mine for m in data["MEM"] if m["stage"] == stage]
        return {key: sorted(m[f"linux_{key}_bytes"] for m in found)[len(found) // 2] for key in ("pss", "rss")}

    episodes = all_of("FORGE", "episode_ns")
    turn_ns = [t for run in turns for t in run["turn_ns"]]
    result = {
        "processes": {"workload": len(mine), "python_worker": len(turns)},
        "jit_compile_ns": distribution(data["FORGE"][0]["compile_ns"] for data in mine),
        "cache_load_ns": distribution(all_of("FORGE", "cache_load_ns")),
        "guest_episode_ns": distribution(episodes),
        "guest_episodes_per_second": round(len(episodes) * 1e9 / sum(episodes), 2),
        "file_cycle_ns": distribution(all_of("FILE_IO", "iteration_ns")),
        "mmap_munmap_pair_ns": distribution(all_of("MMAP", "pair_ns")),
        "cow_fork_ns": distribution(all_of("COW", "fork_ns")),
        "cow_rewind_ns": distribution(all_of("COW", "rewind_ns")),
        "python_worker_ready_ns": distribution(run["setup_ns"] for run in turns),
        "python_turn_ns": distribution(turn_ns),
        "python_turns_per_second": round(len(turn_ns) * 1e9 / sum(turn_ns), 2),
        "median_memory_bytes": {
            "note": "Linux guest readings. Darwin ri_phys_footprint does not exist in the guest, so PSS and RSS are reported.",
            "workload_start": memory("start"),
            "workload_live": memory("live"),
            "python_worker_ready": {
                key: sorted(run["stats"][0]["result"]["memory"][i] for run in turns)[len(turns) // 2]
                for i, key in enumerate(("pss", "rss"))
            },
            "python_worker_after_128_turns": {
                key: sorted(run["stats"][1]["result"]["memory"][i] for run in turns)[len(turns) // 2]
                for i, key in enumerate(("pss", "rss"))
            },
        },
        "sha256": {
            "forge_output": sorted({data["FORGE"][0]["output_sha256"] for data in mine}),
            "file_bytes": sorted({data["FILE_IO"][0]["sha256"] for data in mine}),
            "cow_image": sorted({data["COW"][0]["sha256"] for data in mine}),
            "python_replies": sorted({run["replies_sha256"] for run in turns}),
        },
    }
    if mode == "jail":
        reports = [data["JAIL"][0] for data in mine]
        result["jail_apply_ns_fresh_processes"] = distribution(apply_ns)
        result["jail_apply_ns_in_workload"] = distribution(r["setup_ns"] for r in reports)
        result["landlock_abi"] = sorted({r["landlock_abi"] for r in reports})
        result["seccomp_instructions"] = sorted({r["seccomp_instructions"] for r in reports})
        result["warnings"] = sorted({w for r in reports for w in r["warnings"]})
    return result


def main():
    tests = {
        arch: build(JAIL, target, "test", "--no-run")
        for arch, target in (("arm64", "aarch64-unknown-linux-gnu"), ("x86_64", "x86_64-unknown-linux-gnu"))
    }
    worker = build(ENGINE, "aarch64-unknown-linux-gnu", "build", "--bin", "wasmer8-omniworld")["wasmer8-omniworld"]

    arm, apply_ns = matrix("arm64", tests["arm64"], latency=APPLY_PROCESSES)
    print("arm64 matrix", arm["passed"], arm["summaries"], flush=True)
    bare = without_landlock(tests["arm64"])
    print("no landlock", bare["passed"], flush=True)
    x86, _ = matrix("x86_64", tests["x86_64"])
    print("x86_64 matrix", x86["passed"], x86["summaries"], flush=True)
    bench = workloads(worker)
    print("workloads done", flush=True)
    with tempfile.TemporaryDirectory() as folder:
        python, jailed_lines = python_worker(worker, folder)
    print("python worker done", flush=True)

    before, after = (summary(mode, bench, python, apply_ns) for mode in ("nojail", "jail"))
    after["escape_matrix"] = {"arm64": arm, "x86_64": x86, "arm64_without_landlock": bare}
    jailed = [data for mode, data in bench if mode == "jail"]
    workers = [data["WORKER"][0] for _, data in python]
    checks = [
        {
            "name": "Escape attempts blocked on ARM64",
            "passed": arm["passed"],
            "detail": f"{arm['kernel']}. {arm['unit_tests']} Root and uid 65534: {json.dumps(arm['summaries'])}",
        },
        {
            "name": "Escape attempts blocked on x86-64",
            "passed": x86["passed"],
            "detail": f"{x86['kernel']} under emulation. {x86['unit_tests']} Root and uid 65534: {json.dumps(x86['summaries'])}",
        },
        {
            "name": "Kernel without Landlock",
            "passed": bare["passed"],
            "detail": f"LSM list {bare['lsm']}. Strict mode refused to start twice. Best effort continued twice and the filter still killed execve.",
        },
        {
            "name": "Jail active during the workloads",
            "passed": len(jailed) == 4 and all(d["JAIL"][0]["landlock_enforced"] is True for d in jailed)
            and jailed_lines == 2 and len(apply_ns) == APPLY_PROCESSES,
            "detail": "Four jailed workload processes and two jailed Python workers each reported Landlock enforced before any guest code ran.",
        },
        {
            "name": "Same results with and without the jail",
            "passed": before["sha256"] == after["sha256"] and all(len(v) == 1 for v in after["sha256"].values())
            and all(d["COW"][0]["parity"] is True and d["COW"][0]["dirty_tracked_rewinds"] == d["COW"][0]["rewinds"]
                    for _, d in bench),
            "detail": "Forge outputs, file bytes, copy-on-write images and all Python worker replies have one SHA-256 each across every process. Every rewind used the dirty-page path through /proc/self/pagemap.",
        },
        {
            "name": "Python and SQLite worker under the jail",
            "passed": all(w["error_replies"] == 0 and w["exit_code"] == 0 and len(w["turn_ns"]) == EPISODES * len(COMMANDS)
                          and w["stats"][1]["result"]["turns"] == EPISODES * len(COMMANDS) for w in workers),
            "detail": "Each of four workers answered 128 turns and two grades with no error reply and exited with status 0.",
        },
    ]
    save(
        "SEC-22", __file__, before, after, checks,
        "Static Linux binaries cross-built on macOS. Disposable two-vCPU Debian 6.1 guests with no network: ARM64 under "
        "Apple's hypervisor for every timing, x86-64 under QEMU emulation for the escape matrix only. Baseline is the same "
        "binary without the jail. Workload processes ran in A B B A A B B A order and Python workers in A B B A order, one "
        "at a time. Timings are taken inside the guest and include hypervisor noise. The jail cannot be removed, so every "
        "trial is a fresh process. apply() latency comes from 200 fresh processes.",
    )


if __name__ == "__main__":
    main()
