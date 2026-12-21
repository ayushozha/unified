"""Gate 3 runner for the guest egress scope work (SEC-17a/17b, SEC-20a, SEC-17c).

Run on Linux from a git checkout of ayushozha/unified:

    python3 benchmarks/security/egress_scope.py SEC-17a [--base origin/main] [--rounds 5]

For each side (the base ref and HEAD) it exports the tree with `git archive`, builds the
sub-feature's benchmark in release mode and runs it `--rounds` times, one side after the
other, never in parallel. Each round prints per-operation latency percentiles; the record
keeps every round and the median of each percentile. Peak RSS comes from `/usr/bin/time -v`.
Then it runs the sub-feature's test commands on HEAD and records their `test result` lines.
"""

import argparse
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WLK = "vendor/wasmer-next/wlk"

# Per sub-feature: which example to time, which bench file to copy into the base when it
# predates it, and which test commands prove the change (run in the WLK workspace on HEAD).
CONFIG = {
    "SEC-17a": {
        "capabilities": ["SEC-17", "SEC-20"],
        "workspace": WLK,
        "package": "wlk-vnet",
        "example": "admission_bench",
        "bench_file": "crates/vnet/examples/admission_bench.rs",
        "args": ["20000"],
        "tests": [
            ["cargo", "test", "--locked", "-p", "wlk-vnet"],
            ["cargo", "test", "--locked", "-p", "wlk-kernel", "net::"],
        ],
        "method": "One host process per round. An allow-all embedder policy is installed on a "
        "host-default namespace with no backend. Each sample times one connect() on a fresh TCP "
        "or UDP socket to 192.0.2.1:443, which runs the policy admission and then fails to route. "
        "The first 1,000 samples per transport are discarded as warm-up.",
    },
    "SEC-17b": {
        "capabilities": ["SEC-17", "SEC-20"],
        "workspace": WLK,
        "package": "wlk-policy",
        "example": "scope_bench",
        "bench_file": "crates/policy/examples/scope_bench.rs",
        "args": ["20000"],
        # The base has no scope policy to time, so both sides come from HEAD's binary:
        # operations named baseline_* are the allow-all policy of SEC-17a.
        "same_binary_baseline": "baseline_",
        "tests": [
            ["cargo", "test", "--locked", "-p", "wlk-policy"],
            ["cargo", "test", "--locked", "-p", "wlk-vnet"],
            ["cargo", "clippy", "--locked", "-p", "wlk-policy", "--all-targets", "--", "-D", "warnings"],
        ],
        "method": "One host process per round on HEAD. Each connect sample times one connect() on a "
        "fresh socket in a host-default namespace with no backend, so the policy runs and routing then "
        "fails. baseline_* use an allow-all policy (the SEC-17a hook alone); scope_* use ScopePolicy "
        "with a five-rule document; large_* with 1,001 host and 1,001 CIDR rules. dns_* time one "
        "allows_domain call. The first 1,000 samples per operation are discarded as warm-up.",
     },
    "SEC-20a": {
        "capabilities": ["SEC-20", "SEC-17"],
        "workspace": WLK,
        "package": "wlk-policy",
        "example": "scope_bench",
        "bench_file": "crates/policy/examples/scope_bench.rs",
        "args": ["20000"],
        "tests": [
            ["cargo", "test", "--locked", "-p", "wlk-policy"],
            ["cargo", "test", "--locked", "-p", "wlk-vnet"],
            ["cargo", "clippy", "--locked", "-p", "wlk-policy", "--all-targets", "--", "-D", "warnings"],
        ],
        "method": "The SEC-17b scope benchmark built on the base (ScopePolicy without the DNS firewall) "
        "and on HEAD, one process per round, sides one after the other. Same operations as SEC-17b: "
        "connect() admission on a host-default namespace with no backend and allows_domain, with a "
        "five-rule and a 2,002-rule document. The first 1,000 samples per operation are discarded.",
    },
    "SEC-17c": {
        "capabilities": ["SEC-17", "SEC-20"],
        "workspace": "vendor/wasmer-next",
        # The workspace patches crates from vendor/wasmer-engine.
        "export": ["vendor/wasmer-next", "vendor/wasmer-engine"],
        "package": "unified-scope",
        "example": "sidecar_bench",
        "bench_file": "lib/scope-sidecar/examples/sidecar_bench.rs",
        "args": ["2000"],
        # The base has no sidecar: baseline_* is a host-network sandbox with no rules, timed by
        # the same binary in the same round.
        "same_binary_baseline": "baseline_",
        "tests": [
            ["cargo", "test", "--locked", "-p", "unified-scope", "--", "--include-ignored"],
            ["cargo", "clippy", "--locked", "-p", "unified-scope", "--no-deps", "--all-targets", "--", "-D", "warnings"],
        ],
        "method": "One host process per round on HEAD. A CPython 3.13 WASIX guest times each TCP connect() "
        "with time.perf_counter_ns to a listener on the host's own address. baseline_guest_connect runs in a "
        "host-network sandbox with no rules; scope_guest_connect runs through the sidecar with ScopePolicy "
        "allowing that /32 and port; scope_guest_connect_denied times a connect the policy refuses. The first "
        "10% of samples per operation are discarded as warm-up.",
    },
}


def run(cmd, cwd, env=None, check=True):
    done = subprocess.run(cmd, cwd=cwd, env=env, text=True, capture_output=True)
    if check and done.returncode:
        sys.exit(f"command failed ({done.returncode}): {' '.join(cmd)}\n{done.stdout[-4000:]}\n{done.stderr[-4000:]}")
    return done


def export(ref, dest, paths):
    archive = subprocess.run(["git", "archive", ref, *paths], cwd=ROOT, capture_output=True, check=True)
    subprocess.run(["tar", "-x", "-C", str(dest)], input=archive.stdout, check=True)


def side(ref, cfg, rounds, scratch, cache):
    tree = scratch / ref.replace("/", "_")
    tree.mkdir(parents=True)
    export(ref, tree, cfg.get("export", [cfg["workspace"]]))
    ws = tree / cfg["workspace"]
    bench = ws / cfg["bench_file"]
    if not bench.exists():
        bench.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / cfg["workspace"] / cfg["bench_file"], bench)
    env = dict(os.environ, CARGO_TARGET_DIR=str(cache / ref.replace("/", "_")))
    run(["cargo", "build", "--release", "--locked", "-p", cfg["package"], "--example", cfg["example"]], ws, env)
    binary = Path(env["CARGO_TARGET_DIR"]) / "release" / "examples" / cfg["example"]
    results = []
    for _ in range(rounds):
        done = run(["/usr/bin/time", "-v", str(binary), *cfg["args"]], ws)
        rss = int(re.search(r"Maximum resident set size \(kbytes\): (\d+)", done.stderr).group(1)) * 1024
        results.append({"ops": json.loads(done.stdout), "max_rss_bytes": rss})
    return summarize(results)


def summarize(results):
    ops = {}
    for name in results[0]["ops"]:
        rows = [r["ops"][name] for r in results]
        ops[name] = {
            "n_per_round": rows[0]["n"],
            "rounds": len(rows),
            **{k: statistics.median(r[k] for r in rows) for k in ("p50_ns", "p95_ns", "p99_ns", "mean_ns")},
            "per_round": rows,
        }
    rss = [r["max_rss_bytes"] for r in results]
    return {
        "latency": ops,
        "memory": {
            "max_rss_bytes_median": statistics.median(rss),
            "max_rss_bytes_per_round": rss,
            "ri_phys_footprint": None,
            "note": "Linux host: ri_phys_footprint is a Darwin counter and does not exist here; peak RSS from /usr/bin/time -v.",
        },
    }


def split(summary, keep):
    return {**summary, "latency": {k: v for k, v in summary["latency"].items() if keep(k)}}


def tests(cfg):
    checks = []
    for cmd in cfg["tests"]:
        done = run(cmd, ROOT / cfg["workspace"], check=False)
        lines = re.findall(r"test result: .*", done.stdout)
        failed = sum(int(m) for m in re.findall(r"(\d+) failed", " ".join(lines)))
        checks.append({
            "name": " ".join(cmd),
            # A test command must report results; a lint passes on its exit status alone.
            "passed": done.returncode == 0 and failed == 0 and (bool(lines) or cmd[1] != "test"),
            "detail": "; ".join(l for l in lines if not l.startswith("test result: ok. 0 passed"))
            or ("no findings" if done.returncode == 0 else done.stderr[-500:]),
        })
    return checks


def hardware():
    cpu = "unknown"
    for line in Path("/proc/cpuinfo").read_text().splitlines():
        if line.startswith("model name"):
            cpu = line.split(":", 1)[1].strip()
            break
    mem = int(re.search(r"MemTotal:\s+(\d+)", Path("/proc/meminfo").read_text()).group(1))
    rustc = run(["rustc", "--version"], ROOT / WLK).stdout.strip()
    return {
        "cpu": cpu,
        "cores": os.cpu_count(),
        "ram_gb": round(mem / 1024 / 1024, 1),
        "os": f"{platform.system()} {platform.release()} {platform.machine()}",
        "compiler": rustc,
    }


def dumps(record):
    """Indented JSON with every object that holds no other object or list on one line."""
    text = json.dumps(record, indent=2)
    flat = lambda m: re.sub(r"\s*\n\s*", " ", m.group(0)).replace("{ ", "{").replace(" }", "}")
    return re.sub(r"\{[^{}\[\]]*\}", flat, text)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("id", choices=sorted(CONFIG))
    parser.add_argument("--base", default="origin/main")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--out")
    args = parser.parse_args()
    cfg = CONFIG[args.id]
    cache = Path(os.environ.get("EGRESS_SCOPE_CACHE", Path.home() / ".cache" / "unified-egress-scope"))
    with tempfile.TemporaryDirectory() as tmp:
        scratch = Path(tmp)
        head = side("HEAD", cfg, args.rounds, scratch, cache)
        prefix = cfg.get("same_binary_baseline")
        if prefix:
            base = split(head, lambda name: name.startswith(prefix))
            head = split(head, lambda name: not name.startswith(prefix))
        else:
            base = side(args.base, cfg, args.rounds, scratch, cache)
    checks = tests(cfg)
    record = {
        "schema_version": "1.0.0",
        "subfeature_id": args.id,
        "capability_ids": cfg["capabilities"],
        "timestamp_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "hardware": hardware(),
        "reproduce_command": f"python3 benchmarks/security/egress_scope.py {args.id} --base {args.base} --rounds {args.rounds}",
        "method": cfg["method"],
        "base_ref": run(["git", "rev-parse", args.base], ROOT).stdout.strip(),
        "candidate_ref": run(["git", "rev-parse", "HEAD"], ROOT).stdout.strip(),
        "baseline_metrics": base,
        "candidate_metrics": head,
        "correctness_checks": checks,
        "verdict": "PASS" if all(c["passed"] for c in checks) else "FAIL",
    }
    out = Path(args.out) if args.out else ROOT / "records" / args.id / "02-experiment-and-benchmark.json"
    out.write_text(dumps(record) + "\n")
    print(json.dumps({k: record[k] for k in ("verdict", "candidate_ref")}))
    for name, op in {**base["latency"], **head["latency"]}.items():
        b = base["latency"].get(name)
        before = f"{b['p50_ns']} -> " if b else ""
        print(f"{name}: p50 {before}{op['p50_ns']} ns, p99 {op['p99_ns']} ns")


if __name__ == "__main__":
    main()
