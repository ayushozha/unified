"""ACC-01: the inference bridge against two plain clients, on a local stand-in server.

Every client run is a fresh process with a fresh server process. No GPU, vLLM or
SGLang is involved. Usage:

  python3 benchmarks/wlk/inference_bridge.py BINARY --rounds 5 --out result.json

BINARY is the release build of the `parked_bench` example. --lock names a file that
other benchmarks on the machine lock too; it is held for each run, not for the pauses.
"""

import argparse
import contextlib
import fcntl
import json
import os
import statistics
import subprocess
import time

CLIENTS = ("bridge", "bounded", "naive")
WORLDS = (1_000, 10_000, 30_000)
SLOTS, LATENCY_US, WINDOW_US = 256, 20_000, 5_000
SINGLE_CALLS = 2_000
# Closed connections keep their port for 30 s on macOS.
PORT_RELEASE_SECONDS = 35
CLIENT_TIMEOUT_SECONDS = 300


@contextlib.contextmanager
def server(binary, slots, latency_us, window_us):
    command = [binary, "serve", *map(str, (slots, latency_us, window_us))]
    process = subprocess.Popen(command, stdout=subprocess.PIPE, text=True)
    try:
        yield process.stdout.readline().strip()
    finally:
        process.kill()
        process.wait()


def run(args, client, phase, count, settings):
    binary = args.binary
    with open(args.lock or os.devnull, "a") as lock, server(binary, *settings) as url:
        if args.lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
        load = os.getloadavg()[0]
        done = subprocess.run(
            [binary, client, phase, str(count), url],
            stdout=subprocess.PIPE,
            text=True,
            check=True,
            timeout=CLIENT_TIMEOUT_SECONDS,
        )
    if client == "naive" and phase != "single":
        time.sleep(PORT_RELEASE_SECONDS)
    return json.loads(done.stdout) | {"load_1m": load}


def middle(rounds, *path):
    values = []
    for result in rounds:
        for key in path:
            result = result[key]
        if result is not None:
            values.append(result)
    return round(statistics.median(values), 1) if values else None


def summarize_burst(rounds):
    return {
        "rounds": len(rounds),
        "answers_per_second_median": middle(rounds, "answers_per_second"),
        "seconds_median": round(statistics.median(r["seconds"] for r in rounds), 3),
        "client_cpu_seconds_median": round(statistics.median(r["cpu_seconds"] for r in rounds), 3),
        **{f"latency_{p}_us": middle(rounds, "latency", f"{p}_us") for p in ("p50", "p95", "p99")},
        "http_calls_median": middle(rounds, "http_calls"),
        "failed_requests_per_round": [sum(r["errors"].values()) for r in rounds],
        "wrong_answers": sum(r["wrong_answers"] for r in rounds),
        "per_round": rounds,
    }


def summarize_memory(rounds, worlds):
    def per_world(key):
        return round(statistics.median((r["after"][key] - r["before"][key]) / worlds for r in rounds))

    return {
        "ri_phys_footprint_bytes_per_world": per_world("ri_phys_footprint"),
        "rss_bytes_per_world": per_world("rss"),
        "per_round": rounds,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--lock")
    parser.add_argument("--out")
    args = parser.parse_args()

    working = (SLOTS, LATENCY_US, WINDOW_US)
    silent = (0, 0, 0)
    instant = (SLOTS, 0, 0)
    burst = {(c, n): [] for c in CLIENTS for n in WORLDS}
    memory = {(c, n): [] for c in CLIENTS for n in WORLDS}
    single = {c: [] for c in CLIENTS if c != "bounded"}
    load_before = os.getloadavg()[0]
    # Clients alternate inside a round, so drifting machine load hits all of them.
    for _ in range(args.rounds):
        for client in single:
            single[client].append(run(args, client, "single", SINGLE_CALLS, instant))
        for client, worlds in burst:
            burst[client, worlds].append(run(args, client, "burst", worlds, working))
            memory[client, worlds].append(run(args, client, "memory", worlds, silent))
    result = {
        "server": {"slots": SLOTS, "latency_us": LATENCY_US, "window_us": WINDOW_US},
        "best_possible_answers_per_second": SLOTS * 1e6 / (LATENCY_US + WINDOW_US),
        "load_1m_before": load_before,
        "load_1m_after": os.getloadavg()[0],
        "single": {
            c: {f"{p}_us": middle(r, "latency", f"{p}_us") for p in ("p50", "p95", "p99")}
            | {"calls_per_round": r[0]["latency"]["n"], "rounds": len(r)}
            for c, r in single.items()
        },
        "burst": {f"{c}_{n}": summarize_burst(r) for (c, n), r in burst.items()},
        "memory": {f"{c}_{n}": summarize_memory(r, n) for (c, n), r in memory.items()},
    }
    text = json.dumps(result, indent=2)
    if args.out:
        with open(args.out, "w") as file:
            file.write(text + "\n")
    else:
        print(text)


if __name__ == "__main__":
    main()
