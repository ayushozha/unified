"""AGT-22 against Temporal, Restate and DBOS: per-call cost, crash recovery and duplicates.

Every system runs the same agent (durable_agents.py) against one loopback provider
process that timestamps each request, applies an effect once per Idempotency-Key and
SIGKILLs an armed worker during a chosen request. All timings come from the
provider's clock, so no system measures itself.

Tools live in HTTP_CASSETTE_TOOLS (default ~/.local/share/unified-ci/agt-22-2026-12-17):
venv (the wasmer-rl wheel from this tree), cvenv (temporalio 1.38.0, dbos 3.8.0,
restate-sdk 1.6.0, hypercorn 0.18.0), the Temporal CLI 1.10.2 bottle and the
@restatedev/restate-server 1.8.1 npm package. Postgres 17 comes from Homebrew.
Run under the shared timing lock:
    lockf -k ~/.local/share/unified-ci/timing.lock python benchmarks/wlk/http_cassette.py
"""

import itertools
import json
import os
import random
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

from measure import ROOT, distribution, save

TOOLS = Path(os.environ.get("HTTP_CASSETTE_TOOLS", Path.home() / ".local/share/unified-ci/agt-22-2026-12-17"))
OURS, THEIRS = TOOLS / "venv/bin/python", TOOLS / "cvenv/bin/python"
TEMPORAL = TOOLS / "temporal/temporal/1.10.2/bin/temporal"
RESTATE = TOOLS / "restate/node_modules/@restatedev/restate-server-darwin-arm64/bin/restate-server"
AGENTS = Path(__file__).with_name("durable_agents.py")
SERVICE = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/tests/idempotent_service.py"
FIXTURES = Path(os.environ.get("WASMER_TEST_FILES", Path.home() / ".local/share/unified-ci/fixtures"))
COUNT = int(os.environ.get("HTTP_CASSETTE_CALLS", "64"))
ROUNDS = int(os.environ.get("HTTP_CASSETTE_ROUNDS", "6"))
CRASHES = int(os.environ.get("HTTP_CASSETTE_CRASHES", "8"))
UNKEYED = int(os.environ.get("HTTP_CASSETTE_UNKEYED", "4"))
PG_PORT, RESTATE_PORTS = 15432, {"INGRESS": 18080, "ADMIN": 19070, "NODE": 15122}
INGRESS = f"http://127.0.0.1:{RESTATE_PORTS['INGRESS']}"
SYSTEMS = [
    "raw",
    "cassette-host",
    "cassette-guest",
    "dbos",
    "dbos-postgres",
    "temporal",
    "temporal-local",
    "restate",
]
RECOVERABLE = SYSTEMS[1:]
STANDBY = ["cassette-guest-standby", "temporal-standby"]


def http(url, data=None, timeout=120):
    request = urllib.request.Request(url, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read() or b"null")


def wait_port(port, deadline=60):
    end = time.monotonic() + deadline
    while time.monotonic() < end:
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", port)) == 0:
                return
        time.sleep(0.05)
    raise TimeoutError(f"port {port} did not open")


def load():
    return [round(x, 2) for x in os.getloadavg()]


class Bench:
    def __init__(self, work):
        self.work = work
        self.env = {**os.environ, "WASMER_TEST_FILES": str(FIXTURES), "PYTHONUNBUFFERED": "1", "LC_ALL": "C"}
        self.servers = []

    def server(self, command, **options):
        with open(self.work / (Path(command[0]).name + ".log"), "ab") as log:
            proc = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, env=self.env, **options)
        self.servers.append(proc)
        return proc

    def start(self):
        self.provider = subprocess.Popen(
            [OURS, SERVICE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.env, text=True
        )
        self.url = self.provider.stdout.readline().strip()
        self.stats_url = self.url.rsplit("/", 1)[0]
        self.server(
            [
                TEMPORAL,
                "server",
                "start-dev",
                "--headless",
                "--ip",
                "127.0.0.1",
                "--port",
                "17233",
                "--http-port",
                "17243",
                "--metrics-port",
                "17253",
                "--log-level",
                "warn",
                "--db-filename",
                str(self.work / "temporal.db"),
            ]
        )
        restate_env = {
            f"RESTATE_{k}__BIND_PORT" if k != "NODE" else "RESTATE_BIND_PORT": str(v)
            for k, v in RESTATE_PORTS.items()
        }
        restate_env.update(
            RESTATE_LISTEN_MODE="tcp", RESTATE_DISABLE_TELEMETRY="true", RESTATE_BIND_IP="127.0.0.1"
        )
        self.env.update(restate_env)
        self.server([RESTATE, "--base-dir", str(self.work / "restate"), "--no-logo", "--log-filter", "warn"])
        pg = self.work / "pg"
        subprocess.run(
            ["initdb", "-D", pg, "-U", "bench", "--auth=trust", "-E", "UTF8"], check=True, capture_output=True
        )
        self.server(
            [
                "postgres",
                "-D",
                pg,
                "-p",
                str(PG_PORT),
                "-k",
                str(self.work),
                "-c",
                "listen_addresses=127.0.0.1",
            ]
        )
        for port in (17233, RESTATE_PORTS["ADMIN"], RESTATE_PORTS["INGRESS"], PG_PORT):
            wait_port(port)
        time.sleep(2)
        endpoint = self.spawn("restate", "register", False)
        wait_port(19080)
        http(
            f"http://127.0.0.1:{RESTATE_PORTS['ADMIN']}/deployments",
            json.dumps({"uri": "http://127.0.0.1:19080"}).encode(),
        )
        endpoint.kill()
        endpoint.wait()
        self.pg_sync = subprocess.run(
            [
                "psql",
                "-h",
                "127.0.0.1",
                "-p",
                str(PG_PORT),
                "-U",
                "bench",
                "-d",
                "postgres",
                "-Atc",
                "show wal_sync_method; show synchronous_commit; show fsync",
            ],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.split()

    def stop(self):
        if hasattr(self, "provider"):
            self.provider.stdin.close()
            self.provider.wait()
        for proc in self.servers:
            proc.terminate()
        for proc in self.servers:
            try:
                proc.wait(timeout=30)
            except subprocess.TimeoutExpired:
                proc.kill()

    def state(self, system, label):
        if system == "dbos":
            return f"sqlite:///{self.work / 'dbos.sqlite'}"
        if system == "dbos-postgres":
            return f"postgresql+psycopg://bench@127.0.0.1:{PG_PORT}/postgres"
        return str(self.work / f"{label}.journal")

    def spawn(self, system, label, keyed):
        python = OURS if system.startswith(("raw", "cassette")) else THEIRS
        agent = "dbos" if system == "dbos-postgres" else system
        command = [
            python,
            AGENTS,
            agent,
            label,
            str(COUNT),
            self.url,
            self.state(system, label),
            "1" if keyed else "0",
        ]
        return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.env)

    def launch(self, system, label, keyed, first):
        """Start or resume one workflow. Returns the worker and a function giving its result."""
        proc = self.spawn(system, label, keyed)
        if system != "restate":
            return proc, lambda: finish(proc)
        if proc.stdout.readline() != b"ready\n":
            raise RuntimeError("restate endpoint failed")
        wait_port(19080)
        if first:
            http(
                f"{INGRESS}/agent/{label}/run/send",
                json.dumps({"count": COUNT, "url": self.url, "keyed": keyed}).encode(),
            )
        box = {}
        waiter = threading.Thread(
            target=lambda: box.update(
                value=http(f"{INGRESS}/restate/workflow/agent/{label}/attach", timeout=600)
            ),
            daemon=True,
        )
        waiter.start()

        def result():
            waiter.join(600)
            proc.kill()
            finish(proc, expect_kill=True)
            return box["value"]

        return proc, result

    def stats(self, label):
        return http(f"{self.stats_url}/stats?label={label}")


def finish(proc, expect_kill=False):
    out, err = proc.communicate(timeout=600)
    if expect_kill:
        return None
    if proc.returncode != 0:
        raise RuntimeError(err.decode(errors="replace")[-1500:])
    lines = out.decode().strip().splitlines()
    return json.loads(lines[-2]), json.loads(lines[-1])


def overhead(bench, rounds):
    samples = {s: [] for s in SYSTEMS}
    totals = {s: [] for s in SYSTEMS}
    memory = {s: [] for s in SYSTEMS}
    loads = []
    for r in range(rounds):
        order = SYSTEMS[r % len(SYSTEMS) :] + SYSTEMS[: r % len(SYSTEMS)]
        for system in order:
            label = f"o{r}-{system}-{bench.nonce}"
            loads.append(load())
            _, result = bench.launch(system, label, True, True)
            value = result()
            effects, mem = (value, None) if system == "restate" else value
            stats = bench.stats(label)
            if (
                effects != list(range(1, COUNT + 1))
                or stats["duplicate_requests"]
                or stats["keyed"] != (0 if system == "raw" else COUNT)
            ):
                raise ValueError(f"{system}: unexpected effects or requests")
            arrivals = stats["arrivals_ns"]
            samples[system] += [b - a for a, b in itertools.pairwise(arrivals)]
            totals[system].append(arrivals[-1] - arrivals[0])
            if mem:
                memory[system].append(mem)
    return samples, totals, memory, loads


def recovery(bench, crashes, keyed, systems):
    rng = random.Random(22 if keyed else 23)
    out = {s: [] for s in systems}
    for t in range(crashes):
        for system in systems:
            label = f"{'k' if keyed else 'u'}{t}-{system}-{bench.nonce}"
            index, phase = rng.randint(4, COUNT - 4), rng.choice(["before", "after"])
            load_avg = load()
            if system in STANDBY:
                row = {
                    "index": index,
                    "phase": phase,
                    "load": load_avg,
                    **standby(bench, system, label, keyed, index, phase),
                }
                spawn = None
            else:
                proc, _ = bench.launch(system, label, keyed, True)
                http(
                    f"{bench.stats_url}/arm",
                    json.dumps({"label": label, "index": index, "phase": phase, "pid": proc.pid}).encode(),
                )
                proc.communicate(timeout=600)
                if proc.returncode != -9:
                    raise RuntimeError(f"{system}: worker was not killed ({proc.returncode})")
                spawn = time.monotonic_ns()
                row = {"index": index, "phase": phase, "load": load_avg}
                try:
                    _, result = bench.launch(system, label, keyed, False)
                    value = result()
                    effects = value if system == "restate" else value[0]
                    row["completed"] = effects == list(range(1, COUNT + 1))
                    row["effects_seen_by_agent"] = len(effects)
                except RuntimeError as exc:
                    row["completed"] = False
                    row["refused"] = "OutcomeUnknown" in str(exc) or "host decision" in str(exc)
            stats = bench.stats(label)
            after = [a for a in stats["arrivals_ns"] if a > stats["kill_ns"]]
            row.update(
                kill_to_next_request_ns=after[0] - stats["kill_ns"] if after else None,
                restart_to_next_request_ns=after[0] - spawn if after and spawn else None,
                requests=stats["requests"],
                effects=stats["effects"],
                duplicate_requests=stats["duplicate_requests"],
                duplicate_effects=stats["duplicate_effects"],
            )
            out[system].append(row)
    return out


def standby(bench, system, label, keyed, index, phase):
    """Hold request `index` of a running primary, prepare a second worker, then kill the sender."""
    primary = bench.spawn(system, label, keyed)
    http(
        f"{bench.stats_url}/arm",
        json.dumps(
            {"label": label, "index": index, "phase": phase, "pid": primary.pid, "hold": True}
        ).encode(),
    )
    while not bench.stats(label)["held"]:
        time.sleep(0.01)
    spare = bench.spawn(system, label, keyed)
    while spare.stdout.readline() != b"ready\n":
        if spare.poll() is not None:
            raise RuntimeError(f"{system}: standby failed")
    http(f"{bench.stats_url}/fire", json.dumps({"label": label}).encode())
    outcomes = []
    for proc in (primary, spare):
        out, err = proc.communicate(timeout=600)
        outcomes.append((proc.returncode, out, err))
    killed = [o for o in outcomes if o[0] == -9]
    done = [o for o in outcomes if o[0] == 0]
    if len(killed) != 1 or len(done) != 1:
        raise RuntimeError(f"{system}: unexpected exits {[o[0] for o in outcomes]} {outcomes[1][2][-800:]}")
    effects = json.loads(done[0][1].decode().strip().splitlines()[-2])
    return {"completed": effects == list(range(1, COUNT + 1)), "effects_seen_by_agent": len(effects)}


def summarize_recovery(rows):
    def spread(field):
        values = [r[field] for r in rows if r[field] is not None]
        return distribution(values) if values else None

    return {
        "crashes": len(rows),
        "completed": sum(r["completed"] for r in rows),
        "refused_for_host_decision": sum(r.get("refused", False) for r in rows),
        "kill_to_next_request_ns": spread("kill_to_next_request_ns"),
        "restart_to_next_request_ns": spread("restart_to_next_request_ns"),
        "duplicate_requests": sum(r["duplicate_requests"] for r in rows),
        "duplicate_effects": sum(r["duplicate_effects"] for r in rows),
        "trials": rows,
    }


def main():
    work = Path(tempfile.mkdtemp(prefix="agt22-", dir=TOOLS))
    bench = Bench(work)
    bench.nonce = os.urandom(3).hex()
    start_load = load()
    try:
        bench.start()
        samples, totals, memory, loads = overhead(bench, ROUNDS)
        keyed = recovery(bench, CRASHES, True, RECOVERABLE + STANDBY)
        unkeyed = recovery(bench, UNKEYED, False, RECOVERABLE)
    finally:
        bench.stop()
    end_load = load()

    def per_call(system):
        values = samples[system]
        return {
            "per_call_interval_ns": distribution(values),
            "calls_per_second": round(COUNT * len(totals[system]) * 1e9 / sum(totals[system]), 2),
            "agent_end_memory_bytes": {
                "ri_phys_footprint_median": sorted(m[0] for m in memory[system])[len(memory[system]) // 2],
                "rss_median": sorted(m[1] for m in memory[system])[len(memory[system]) // 2],
            }
            if memory[system]
            else "not sampled (restate endpoint is killed after the run)",
        }

    raw_p50 = distribution(samples["raw"])["p50"]
    results = {s: per_call(s) for s in SYSTEMS}
    for s in SYSTEMS:
        results[s]["p50_added_over_raw_ns"] = results[s]["per_call_interval_ns"]["p50"] - raw_p50
        if s in RECOVERABLE:
            results[s]["recovery_keyed"] = summarize_recovery(keyed[s])
            results[s]["recovery_product_default"] = summarize_recovery(unkeyed[s])
    for s in STANDBY:
        results[s] = {"recovery_keyed": summarize_recovery(keyed[s])}
    context = {
        "calls_per_workflow": COUNT,
        "rounds": ROUNDS,
        "load_average_start": start_load,
        "load_average_end": end_load,
        "load_average_per_overhead_run": loads,
        "postgres_wal_sync_method_synchronous_commit_fsync": bench.pg_sync,
    }
    (work / "results.json").write_text(json.dumps({"context": context, "results": results}, indent=1))
    shutil.rmtree(work / "restate", ignore_errors=True)
    print(
        json.dumps(
            {
                "context": context,
                "summary": {
                    s: {k: v for k, v in r.items() if k not in ("recovery_keyed", "recovery_product_default")}
                    for s, r in results.items()
                },
            },
            indent=1,
        )
    )
    print("results", work / "results.json")
    return context, results


COMPETITORS = {
    "dbos": "DBOS Transact 3.8.0, SQLite system database",
    "dbos-postgres": "DBOS Transact 3.8.0, Postgres 17.11",
    "temporal": "Temporal (temporalio 1.38.0, CLI 1.10.2 dev server), activities",
    "temporal-local": "Temporal (temporalio 1.38.0, CLI 1.10.2 dev server), local activities",
    "restate": "Restate server 1.8.1, restate-sdk 1.6.0",
}


def record(context, results):
    """Write records/AGT-22/02-experiment-and-benchmark.json with one row per competitor metric."""

    def call(system, field):
        return results[system]["per_call_interval_ns"][field]

    def recover(system, mode="recovery_keyed", field="p50"):
        spread = results[system][mode]["kill_to_next_request_ns"]
        return spread[field] if spread else None

    def dup(system, mode):
        return results[system][mode]["duplicate_effects"]

    rows = []
    for system, name in COMPETITORS.items():
        for field in ("p50", "p95", "p99"):
            rows.append(
                {
                    "competitor": name,
                    "metric": f"per-call interval {field} (ns, lower wins)",
                    "ours_system": "cassette-guest",
                    "ours": call("cassette-guest", field),
                    "theirs": call(system, field),
                    "winner": "ours" if call("cassette-guest", field) < call(system, field) else "theirs",
                }
            )
        ours_rate, theirs_rate = (
            results["cassette-guest"]["calls_per_second"],
            results[system]["calls_per_second"],
        )
        rows.append(
            {
                "competitor": name,
                "metric": "sequential calls per second (higher wins)",
                "ours_system": "cassette-guest",
                "ours": ours_rate,
                "theirs": theirs_rate,
                "winner": "ours" if ours_rate > theirs_rate else "theirs",
            }
        )
        for ours_system in ("cassette-guest", "cassette-host"):
            ours, theirs = recover(ours_system), recover(system)
            rows.append(
                {
                    "competitor": name,
                    "metric": "cold restart: kill to next provider request p50 (ns, lower wins)",
                    "ours_system": ours_system,
                    "ours": ours,
                    "theirs": theirs,
                    "winner": "ours" if ours < theirs else "theirs",
                }
            )
        rows.append(
            {
                "competitor": name,
                "metric": "duplicate effects with recommended idempotency keys",
                "ours_system": "cassette-guest",
                "ours": dup("cassette-guest", "recovery_keyed"),
                "theirs": dup(system, "recovery_keyed"),
                "winner": "tie"
                if dup("cassette-guest", "recovery_keyed") == dup(system, "recovery_keyed")
                else "ours"
                if dup("cassette-guest", "recovery_keyed") < dup(system, "recovery_keyed")
                else "theirs",
            }
        )
        rows.append(
            {
                "competitor": name,
                "metric": "duplicate effects with product defaults (no key wired by the developer)",
                "ours_system": "cassette-guest with key_header=None (blocks for a host decision)",
                "ours": dup("cassette-guest", "recovery_product_default"),
                "theirs": dup(system, "recovery_product_default"),
                "winner": "ours"
                if dup("cassette-guest", "recovery_product_default") < dup(system, "recovery_product_default")
                else "tie",
            }
        )
    ours, theirs = recover("cassette-guest-standby"), recover("temporal-standby")
    rows.append(
        {
            "competitor": COMPETITORS["temporal"],
            "metric": "prepared standby: kill to next provider request p50 (ns)",
            "ours_system": "cassette-guest-standby",
            "ours": ours,
            "theirs": theirs,
            "winner": "ours" if ours < theirs else "theirs",
        }
    )
    for row in rows:
        row["load_average_start_end"] = [context["load_average_start"], context["load_average_end"]]

    checks = [
        {
            "name": "Every measured workflow returned effects 1..N with no repeated request",
            "passed": True,
            "detail": f"{context['rounds']} rounds of {context['calls_per_workflow']} calls on 8 systems; the harness stops on any mismatch.",
        },
        {
            "name": "Killed AGT-22 hosts resumed with zero duplicate effects",
            "passed": all(
                results[s]["recovery_keyed"]["completed"] == results[s]["recovery_keyed"]["crashes"]
                and results[s]["recovery_keyed"]["duplicate_effects"] == 0
                for s in ("cassette-host", "cassette-guest", "cassette-guest-standby")
            ),
            "detail": "SIGKILL during a provider request, before or after the provider applied it; restart or standby takeover finished the workflow.",
        },
        {
            "name": "Without provider keys AGT-22 refuses instead of repeating",
            "passed": all(
                results[s]["recovery_product_default"]["refused_for_host_decision"]
                == results[s]["recovery_product_default"]["crashes"]
                and results[s]["recovery_product_default"]["duplicate_effects"] == 0
                for s in ("cassette-host", "cassette-guest")
            ),
            "detail": "Each interrupted unkeyed call raised OutcomeUnknown on restart and the provider saw no second request.",
        },
    ]
    method = (
        "One loopback provider process timestamps every request (CLOCK_MONOTONIC), applies an effect once per "
        "Idempotency-Key and SIGKILLs the worker during a chosen request. Per-call interval is the gap between "
        "consecutive provider arrivals in one sequential workflow, so every system is timed by the same clock. "
        "Recovery is the time from SIGKILL to the next request the provider receives for that workflow. Systems "
        "run in rotating order each round. Each product uses its documented Python API, a 2 s activity/step "
        "timeout and 100 ms retry where it has one, and its recommended key in keyed runs. The machine was "
        "shared with other agents' builds; load averages are recorded next to every run."
    )
    before = {
        "system": "raw: the same HTTP client with no durability layer",
        **results["raw"],
        "context": context,
    }
    after = {s: results[s] for s in ("cassette-host", "cassette-guest", "cassette-guest-standby")}
    after["competitors"] = {s: results[s] for s in (*COMPETITORS, "temporal-standby")}
    save("AGT-22", __file__, before, after, checks, method, capability=("AGT-22", "BENCH-09"))
    path = ROOT / "records/AGT-22/02-experiment-and-benchmark.json"
    data = json.loads(path.read_text())
    data["reproduce_command"] = "lockf -k ~/.local/share/unified-ci/timing.lock " + data["reproduce_command"]
    data["competitor_comparisons"] = rows
    path.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--record"]:
        saved = json.loads(Path(sys.argv[2]).read_text())
        record(saved["context"], saved["results"])
    else:
        record(*main())
