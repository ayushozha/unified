"""Compare framed views with copied bytes and JSON for image and audio observations.

FRAMES_PYTHON names a Python with numpy, gymnasium and wasmer_rl (see PYTHONPATH).
"""

import json
import os
import statistics
import subprocess
from pathlib import Path

from measure import distribution, save, trial

RUNS = 5
CONTENTS = {  # name: (guest seed, bytes, warm samples per run)
    "84x84x4_u8": (0, 28_224, 1000),
    "224x224x3_u8": (1, 150_528, 1000),
    "1080p_rgb_u8": (2, 6_220_800, 100),
    "audio_1s_48khz_stereo_i16": (3, 192_000, 1000),
}
BATCH = "batch_64x84x84x4_u8"
BATCH_BYTES, BATCH_COUNT = 64 * 28_224, 200
VECTOR_COUNT = 1000


def load():
    return [float(n) for n in subprocess.check_output(["sysctl", "-n", "vm.loadavg"], text=True).strip("{} \n").split()]


def summary(runs, size):
    warm = [[r[k][1:] for r in runs] for k in ("step", "deliver", "consume")]
    step, deliver, consume = ([t for run in part for t in run] for part in warm)
    read = [a + b for a, b in zip(deliver, consume, strict=True)]
    return {
        "payload_bytes": size,
        "payload_bytes_copied_per_delivery": runs[0]["copied"],
        "heap_bytes_requested_per_delivery": runs[0]["allocated"],
        "deliver_ns": distribution(deliver),
        "deliver_and_read_all_ns": distribution(read),
        "guest_step_ns": distribution(step),
        "first_deliver_ns": distribution(r["deliver"][0] for r in runs),
        "deliveries_per_second": round(len(deliver) * 1e9 / sum(deliver), 1),
        "deliveries_read_in_full_per_second": round(len(read) * 1e9 / sum(read), 1),
        "steps_delivered_and_read_per_second": round(len(read) * 1e9 / (sum(read) + sum(step)), 1),
        "median_memory_bytes": {
            stage: {key: statistics.median(r[stage][i] for r in runs)
                    for i, key in enumerate(("ri_phys_footprint", "rss"))}
            for stage in ("start", "live")
        },
        "sha256": sorted({bytes(r["sha256"]).hex() for r in runs}),
    }


def measure(path, test, count, kind=None):
    runs = [trial("wasmer-world", f"measure::{test}", integration="observation_frames",
                  FRAME_PATH=path, FRAME_KIND=kind, FRAME_COUNT=count) for _ in range(RUNS)]
    if any(len(r[k]) != count + 1 for r in runs for k in ("step", "deliver", "consume")):
        raise ValueError("incomplete trial")
    return runs


def vector(name):
    runs = [json.loads(subprocess.check_output(
        [os.environ["FRAMES_PYTHON"], str(Path(__file__).with_name("observation_vectors.py")), name, str(VECTOR_COUNT)],
        text=True, timeout=600)) for _ in range(RUNS)]
    times = [t for r in runs for t in r["step"][1:]]
    return {"vector_step_ns": distribution(times),
            "frames_per_second": round(8 * len(times) * 1e9 / sum(times), 1),
            "sha256": sorted({r["sha256"] for r in runs})}


if __name__ == "__main__":
    before_load = load()
    results = {path: {} for path in ("copy", "json", "view")}
    for name, (kind, size, count) in CONTENTS.items():
        for path, rows in results.items():
            rows[name] = summary(measure(path, "measure_frames", count, kind), size)
    results["copy"][BATCH] = summary(measure("parts", "measure_batches", BATCH_COUNT), BATCH_BYTES)
    results["view"][BATCH] = summary(measure("batch", "measure_batches", BATCH_COUNT), BATCH_BYTES)
    vectors = {name: vector(name) for name in ("sync", "async", "world")}
    loads = {"before": before_load, "after": load()}
    same = all(len({h for rows in results.values() if name in rows for h in rows[name]["sha256"]}) == 1
               for name in (*CONTENTS, BATCH))
    save("RL-27", __file__,
         {"load_average": loads, "copied_bytes": results["copy"], "json_base64": results["json"]},
         {"load_average": loads, "framed_view": results["view"], "python_pool_8_lanes": vectors["world"]},
         [
             {"name": "Same pixels and samples on every path", "passed": same,
              "detail": "One digest over a sum of every delivered word per content, across all paths and runs."},
             {"name": "Views copy nothing",
              "passed": all(results["view"][n]["payload_bytes_copied_per_delivery"] == 0
                            and results["view"][n]["heap_bytes_requested_per_delivery"] == 0 for n in CONTENTS),
              "detail": "No heap bytes were requested while delivering a single framed view."},
             {"name": "Same screens from every vector runner",
              "passed": len({h for v in vectors.values() for h in v["sha256"]}) == 1,
              "detail": "SHA-256 over every byte of every batch from Gymnasium and the Wasmer pool."},
         ],
         f"{RUNS} fresh release processes per content and path, run one at a time under the shared timing lock while "
         "other builders compiled, so the machine was contended. The first sample of each process is reported "
         "separately. Deliver starts after the guest step and ends when the bytes are ready to read. Read all adds "
         "one pass over every word, which includes the page faults a mapped view defers. The JSON path encodes "
         "base64, serializes, parses and decodes in Rust without a socket; it stands in for the existing OpenEnv "
         "JSON transport, which carries only integers today. Copied payload bytes are counted by the code, not by "
         "hardware. The batch baseline copies each world's bytes and concatenates them. Vector runners step eight "
         "environments that paint the same screen: NumPy in Python for Gymnasium, a Wasm guest for Wasmer.")
    path = Path(__file__).resolve().parents[2] / "records/RL-27/02-experiment-and-benchmark.json"
    record = json.loads(path.read_text())
    record["reproduce_command"] = ("FRAMES_PYTHON=<python with numpy, gymnasium> PYTHONPATH=<unpacked wasmer_rl wheel> "
                                   "python3 benchmarks/wlk/observation_frames.py")
    record["competitor_comparisons"] = [
        {"name": "Gymnasium SyncVectorEnv, 8 environments", **vectors["sync"]},
        {"name": "Gymnasium AsyncVectorEnv with shared memory, 8 processes", **vectors["async"]},
        {"name": "Arrow Flight, Ray object store, EnvPool", "status": "NOT MEASURED",
         "reason": "Not installed here, and this pass does not allow downloads."},
    ]
    path.write_text(json.dumps(record, indent=2) + "\n")
