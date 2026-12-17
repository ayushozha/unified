"""Combine the ENG-19 raw results into records/ENG-19/02-experiment-and-benchmark.json.

Usage: python3 assemble.py <raw dir> <output json>
"""

import json
import platform
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

raw = Path(sys.argv[1])
ours = json.loads((raw / "wasmer-host-views.json").read_text())
py = json.loads((raw / "competitors-python.json").read_text())
node = json.loads((raw / "competitors-node.json").read_text())

MIB = 1 << 20


def label(size):
    return f"{size // MIB} MiB" if size < 1 << 30 else f"{size >> 30} GiB"


def by_size(entries):
    return {e["bytes"]: e for e in entries}


O, P, N = by_size(ours["results"]), by_size(py["sizes"]), by_size(node["sizes"])


def row(metric, size, ours_ns, name, theirs, lower_is_better=True, load=None, note=""):
    if theirs is None:
        return None
    win = ours_ns < theirs if lower_is_better else ours_ns > theirs
    return {
        "metric": metric,
        "payload": label(size),
        "competitor": name,
        "competitor_value": theirs,
        "eng19_value": ours_ns,
        "unit": "ns (p50)" if lower_is_better else "GiB/s (p50)",
        "eng19_wins": win,
        "ratio_competitor_over_eng19": (theirs / ours_ns) if lower_is_better else (ours_ns / theirs),
        "load_average_competitor_run": load,
        "note": note,
    }


def p50(d, *path):
    for key in path:
        if d is None or key not in d:
            return None
        d = d[key]
    return d["p50"] if isinstance(d, dict) and "p50" in d else d


rows = []
for size, o in O.items():
    p, n = P.get(size, {}), N.get(size, {})
    lp, ln = p.get("load_average_after"), n.get("load_average_after")
    usable = p50(o, "time_to_usable_ns", "map_read_only")
    first = p50(o, "transfer_plus_first_full_guest_sum_ns", "map_read_only")
    guest_gib = o["warm_reduction_gib_per_s_p50"]["guest_simd_sum_over_view"]
    pinned_in = p50(o, "pinned_shared_input_signal_ns")
    pinned_rt = p50(o, "result_round_trip_ns", "pinned_shared_view")
    candidates = [
        row("time to usable", size, usable, "Wasmer before ENG-19: copy into warm guest pages",
            p50(o, "time_to_usable_ns", "copy_into_warm_guest_pages")),
        row("time to usable", size, usable, "Wasmer before ENG-19: copy into a fresh guest",
            p50(o, "time_to_usable_ns", "copy_into_fresh_guest")),
        row("time to usable", size, usable, "wasmtime 50.0.1 guest alloc + memcpy (warm pages)",
            p50(p, "wasmtime_guest_alloc_plus_memcpy", "time_to_usable_ns", "memcpy_into_warm_guest_pages"), load=lp),
        row("time to usable", size, usable, "wasmtime 50.0.1 guest alloc + memcpy (fresh guest)",
            p50(p, "wasmtime_guest_alloc_plus_memcpy", "time_to_usable_ns", "memcpy_into_fresh_guest"), load=lp),
        row("time to usable", size, usable, "Node V8 WebAssembly alloc + copy (warm pages)",
            p50(n, "node_v8_webassembly_alloc_plus_copy", "time_to_usable_ns", "copy_into_warm_guest_pages"), load=ln),
        row("time to usable", size, usable, "Pyodide 314.0.8 JS to Python buffer",
            p50(n, "pyodide_js_to_python_buffer", "time_to_usable_ns"), load=ln),
        row("time to usable", size, usable, "pickle 5 out-of-band over a pipe to a native subprocess",
            p50(p, "pickle5_oob_pipe_native_subprocess", "time_to_usable_ns"), load=lp),
        row("time to usable", size, usable, "Arrow IPC over a pipe to a native subprocess",
            p50(p, "arrow_ipc_pipe_native_subprocess", "time_to_usable_ns"), load=lp),
        row("time to usable", size, usable, "Arrow IPC over shared memory to a native subprocess",
            p50(p, "arrow_ipc_shared_memory_native_subprocess", "time_to_usable_ns"), load=lp),
        row("time to usable", size, usable, "Pydantic Monty 1.7.0 bytes input",
            p50(p, "pydantic_monty_1_7_bytes_input", "time_to_usable_ns"), load=lp),
        row("time to usable, data born in shared pages", size, pinned_in,
            "NumPy array born in shared memory, native subprocess notified over a pipe",
            p50(p, "numpy_born_in_shared_memory_native_subprocess", "time_to_usable_ns"), load=lp,
            note="ENG-19 value is one guest call reading the pinned shared view"),
        row("transfer plus first full guest pass", size, first, "Wasmer before ENG-19: copy into warm guest pages",
            p50(o, "transfer_plus_first_full_guest_sum_ns", "copy_into_warm_guest_pages")),
        row("transfer plus first full guest pass", size, first, "Wasmer before ENG-19: copy into a fresh guest",
            p50(o, "transfer_plus_first_full_guest_sum_ns", "copy_into_fresh_guest")),
        row("transfer plus first full guest pass", size, first, "wasmtime 50.0.1 memcpy (warm pages) + guest sum",
            p50(p, "wasmtime_guest_alloc_plus_memcpy", "transfer_plus_first_full_guest_sum_ns", "memcpy_into_warm_guest_pages"), load=lp),
        row("transfer plus first full guest pass", size, first, "wasmtime 50.0.1 memcpy (fresh guest) + guest sum",
            p50(p, "wasmtime_guest_alloc_plus_memcpy", "transfer_plus_first_full_guest_sum_ns", "memcpy_into_fresh_guest"), load=lp),
        row("transfer plus first full guest pass", size, first, "Node V8 copy (warm pages) + guest sum",
            p50(n, "node_v8_webassembly_alloc_plus_copy", "transfer_plus_first_full_guest_sum_ns", "copy_into_warm_guest_pages"), load=ln),
        row("transfer plus first full guest pass", size, first, "Node V8 copy (fresh guest) + guest sum",
            p50(n, "node_v8_webassembly_alloc_plus_copy", "transfer_plus_first_full_guest_sum_ns", "copy_into_fresh_guest"), load=ln),
        row("warm guest reduction throughput", size, guest_gib, "wasmtime 50.0.1 same SIMD guest",
            p.get("wasmtime_guest_alloc_plus_memcpy", {}).get("warm_guest_simd_sum_gib_per_s_p50"), False, lp),
        row("warm guest reduction throughput", size, guest_gib, "Node V8 same SIMD guest",
            n.get("node_v8_webassembly_alloc_plus_copy", {}).get("warm_guest_simd_sum_gib_per_s_p50"), False, ln),
        row("warm guest reduction throughput", size, guest_gib, "Pyodide pure Python sum",
            n.get("pyodide_js_to_python_buffer", {}).get("pure_python_sum_gib_per_s_p50"), False, ln),
        row("warm guest reduction throughput", size, guest_gib, "native NumPy sum (ceiling, not sandboxed)",
            p.get("native_in_process_numpy_zero_copy", {}).get("numpy_sum_gib_per_s_p50"), False, lp),
        row("guest result round trip into a host buffer", size, pinned_rt, "Wasmer before ENG-19: guest memory then copy out",
            p50(o, "result_round_trip_ns", "guest_memory_then_copy_out")),
        row("guest result round trip into a host buffer", size, pinned_rt, "wasmtime 50.0.1 guest memory then copy out",
            p50(p, "wasmtime_guest_alloc_plus_memcpy", "result_round_trip_ns_guest_memory_then_copy_out"), load=lp),
        row("guest result round trip into a host buffer", size, pinned_rt, "Node V8 guest memory then copy out",
            p50(n, "node_v8_webassembly_alloc_plus_copy", "result_round_trip_ns_guest_memory_then_copy_out"), load=ln),
    ]
    rows += [r for r in candidates if r]

native_usable = {s: p50(e, "native_in_process_numpy_zero_copy", "time_to_usable_ns") for s, e in P.items()}
checks = [{"name": c["name"], "passed": c["passed"], "detail": c["detail"]} for c in ours["checks"]]
sandboxed_losses = [r for r in rows if not r["eng19_wins"] and "not sandboxed" not in r["competitor"]]

record = {
    "schema_version": "1.0.0",
    "subfeature_id": "ENG-19",
    "capability_ids": ["ENG-19"],
    "timestamp_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "hardware": {
        "cpu": "Apple M3 Max",
        "cores": 16,
        "ram_gb": 64.0,
        "os": f"macOS {platform.mac_ver()[0]} arm64",
        "compiler": subprocess.run(["rustc", "+nightly", "--version"], capture_output=True, text=True).stdout.strip(),
    },
    "reproduce_command": "benchmarks/host-views/run.sh",
    "method": (
        "Float64 payloads of 1 MiB, 64 MiB and 1 GiB holding i % 1024, so every summation order is exact. "
        "Time to usable runs from 'the host holds the array' to 'the other side can read it'. For ENG-19 that is "
        "CowLinearMemory::map_host_view (read-only, copy-on-write); each map also tears down the previous "
        "iteration's touched mapping. The guest is the same Wasm SIMD module (guest.wat) in Wasmer (Cranelift), "
        "wasmtime 50.0.1 and Node V8. Subprocess competitors are persistent native Python children. Every suite "
        "ran alone under lockf on ~/.local/share/unified-ci/timing.lock, but other agents kept the machine "
        "heavily loaded (load averages recorded per suite), so absolute numbers are contended. Memory probes run "
        "in fresh processes. Darwin ri_phys_footprint and RSS charge every mapping of a page, so a page shared by "
        "the host and the guest is counted twice; the fan-out probe also reports the system-wide internal page "
        "count, which counts a shared page once (noisy because other processes allocate)."
    ),
    "load_averages": {
        "wasmer_suite_start": ours.get("load_average_start"),
        "wasmer_suite_end": ours.get("load_average_end"),
        "python_competitors_start": py.get("load_average_start"),
        "node_competitors_start": node.get("load_average_start"),
    },
    "baseline_metrics": {
        label(s): {
            "time_to_usable_ns": {k: v for k, v in o["time_to_usable_ns"].items() if k != "map_read_only"},
            "transfer_plus_first_full_guest_sum_ns": {
                k: v for k, v in o["transfer_plus_first_full_guest_sum_ns"].items() if k != "map_read_only"},
            "result_round_trip_ns": o["result_round_trip_ns"]["guest_memory_then_copy_out"],
            "bytes_copied_per_transfer": o["bytes_copied_per_transfer"]["copy_into_guest"],
            "memory_probe": next(m for m in o["memory_probes"] if m["mode"] == "copy"),
        }
        for s, o in O.items()
    },
    "candidate_metrics": {
        label(s): {
            "time_to_usable_ns": o["time_to_usable_ns"]["map_read_only"],
            "transfer_plus_first_full_guest_sum_ns": o["transfer_plus_first_full_guest_sum_ns"]["map_read_only"],
            "pinned_shared_input_signal_ns": o["pinned_shared_input_signal_ns"],
            "result_round_trip_ns": {
                "pinned_shared_view": o["result_round_trip_ns"]["pinned_shared_view"],
                "shared_view_mapped_per_call": o["result_round_trip_ns"]["shared_view_mapped_per_call"],
            },
            "warm_reduction_gib_per_s_p50": o["warm_reduction_gib_per_s_p50"],
            "bytes_copied_per_transfer": o["bytes_copied_per_transfer"]["map_read_only"],
            "memory_probes": [m for m in o["memory_probes"] if m["mode"] != "copy"],
        }
        for s, o in O.items()
    },
    "native_in_process_ceiling_time_to_usable_ns_p50": {label(s): v for s, v in native_usable.items()},
    "wide_table": ours["wide_table"],
    "fanout": ours["fanout"],
    "competitor_comparisons": rows,
    "sandboxed_losses": [f"{r['metric']} {r['payload']} vs {r['competitor']}" for r in sandboxed_losses],
    "not_measured": [
        "Pyodide with NumPy: the NumPy package needs a CDN download outside the official registries.",
        "WASIX CPython/NumPy guest reading a mapped view (follow-up ENG-19c).",
        "Linux: the API returns Unsupported; no Linux numbers.",
    ],
    "correctness_checks": checks,
    "verdict": "PASS" if all(c["passed"] for c in checks) else "FAIL",
}
Path(sys.argv[2]).write_text(json.dumps(record, indent=1) + "\n")
print(f"{len(rows)} comparisons, {len(sandboxed_losses)} sandboxed losses, verdict {record['verdict']}")
for r in sandboxed_losses:
    print("LOSS:", r["metric"], r["payload"], r["competitor"], r["competitor_value"], "vs", r["eng19_value"])
