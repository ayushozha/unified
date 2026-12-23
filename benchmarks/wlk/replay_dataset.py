"""Compare Arrow and Parquet export with the existing recordings and JSON Lines.

Set PYARROW_PYTHON to an interpreter that already has `pyarrow` (and, for one
check, `datasets`). Without it those two parts are recorded as NOT RUN.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SDK = ROOT / "vendor/wasmer-next"
ROUNDS = 20
ROWS = {"scalar": 200_000, "binary": 20_000}
STREAM_ROWS = (100_000, 400_000, 1_600_000)
GROUP_ROWS = 65_536


def pyarrow_child(folder):
    """Runs under PYARROW_PYTHON. Opens our files and times the same conversion."""
    import pyarrow as pa
    import pyarrow.ipc as ipc
    import pyarrow.parquet as pq

    def rows(path):
        with open(path) as lines:
            for number, line in enumerate(lines):
                episode = json.loads(line)
                seen = episode["initial"]
                last = len(episode["steps"]) - 1
                for frame, step in enumerate(episode["steps"]):
                    done = step["terminated"] or step["truncated"]
                    yield (number, frame, seen, step["action"], step["reward"], done,
                           step["terminated"], step["truncated"],
                           step["observation"] if frame == last else None,
                           episode["seed"], "policy-7")
                    seen = step["observation"]

    names = ("episode_index", "frame_index", "observation.state", "action", "next.reward", "next.done",
             "next.terminated", "next.truncated", "next.observation.state", "seed", "policy_version")
    ours = pq.ParquetFile(folder / "scalar.convert")
    table = ours.read()
    types = [table.schema.field(name).type for name in names]

    def convert(target):
        columns = list(zip(*rows(folder / "scalar.jsonl")))
        arrays = [pa.array(column, kind) for column, kind in zip(columns, types)]
        nulls = {name: pa.nulls(len(columns[0]), table.schema.field(name).type)
                 for name in ("timestamp", "state_digest", "next.state_digest")}
        data = dict(zip(names, arrays), index=pa.array(range(len(columns[0])), pa.int64()), **nulls)
        built = pa.table({name: data[name] for name in table.schema.names})
        pq.write_table(built, target, compression="zstd", compression_level=1, row_group_size=GROUP_ROWS)
        return built

    times = []
    for _ in range(6):
        start = time.perf_counter_ns()
        built = convert(folder / "pyarrow.parquet")
        times.append(time.perf_counter_ns() - start)
    with ipc.open_file(folder / "binary.arrow") as file:
        arrow = file.read_all()
    binary = pq.read_table(folder / "binary.parquet")
    result = {
        "python": sys.version.split()[0], "pyarrow": pa.__version__,
        "same_values": all(table[name].equals(built[name]) for name in table.schema.names),
        "binary_formats_agree": arrow.equals(binary) and binary.num_rows == ROWS["binary"],
        "metadata": {key.decode(): value.decode() for key, value in ours.schema_arrow.metadata.items()
                     if key.startswith(b"wasmer.")},
        "row_groups": ours.metadata.num_row_groups,
        "convert_ns": times[1:], "convert_bytes": (folder / "pyarrow.parquet").stat().st_size,
    }
    try:
        import datasets
    except ImportError:
        result["datasets"] = None
    else:
        loaded = datasets.load_dataset("parquet", data_files=str(folder / "scalar.convert"),
                                       split="train", cache_dir=str(folder / "cache"))
        first = loaded[0]
        result["datasets"] = {
            "version": datasets.__version__, "rows": loaded.num_rows, "columns": loaded.column_names,
            "first_row_matches": first == {name: table[name][0].as_py() for name in table.schema.names},
        }
    print("WLK_RESULT " + json.dumps(result))


def result(command, **options):
    run = subprocess.run(command, check=False, capture_output=True, text=True, timeout=1800, **options)
    if run.returncode or run.stdout.count("WLK_RESULT ") != 1:
        raise RuntimeError(run.stderr[-3000:] + run.stdout[-1500:])
    return json.loads(run.stdout.split("WLK_RESULT ", 1)[1].splitlines()[0])


def load_average():
    return float(subprocess.check_output(["sysctl", "-n", "vm.loadavg"], text=True).split()[1])


def main():
    from measure import distribution, save

    build = ["cargo", "+nightly", "build", "--release", "--locked", "-p", "wasmer-replay-dataset",
             "--example", "replay_bench", "--message-format=json-render-diagnostics"]
    lines = subprocess.run(build, cwd=SDK, check=True, stdout=subprocess.PIPE, text=True).stdout.splitlines()
    binary = next(entry["executable"] for entry in map(json.loads, lines)
                  if entry.get("executable") and entry["target"]["name"] == "replay_bench")

    def summary(run, **fields):
        rows = run["rows"]
        stats = {"rows": rows, "bytes_per_step": round(run["bytes"] / rows, 2)}
        for name in ("write", "read"):
            if f"{name}_ns" in run:
                stats[f"{name}_round_ns"] = distribution(run[f"{name}_ns"])
                stats[f"{name}_rows_per_second_p50"] = round(rows * 1e9 / stats[f"{name}_round_ns"]["p50"])
        if "live" in run:
            stats["memory_bytes"] = dict(zip(("ri_phys_footprint", "rss", "peak_ri_phys_footprint"), run["live"]))
        return dict(stats, **fields)

    before, after = {}, {}
    load = [load_average()]
    with tempfile.TemporaryDirectory() as name:
        folder = Path(name)

        def bench(case, workload, rows, rounds):
            return result([binary, case, workload, str(rows), str(rounds), name])

        for workload, rows in ROWS.items():
            for case, side in (("jsonl", before), ("tape", before), ("arrow", after), ("parquet", after)):
                side[f"{workload}_{case}"] = summary(bench(case, workload, rows, ROUNDS))
        convert = bench("convert", "scalar", ROWS["scalar"], ROUNDS)
        after["convert_jsonl_to_parquet"] = summary(convert)
        streams = [bench("stream", "binary", rows, 0) for rows in STREAM_ROWS]
        after["stream_1kib_observations"] = [
            summary(run, before_writing=dict(zip(("ri_phys_footprint", "rss"), run["start"]))) for run in streams]
        load.append(load_average())
        python = os.environ.get("PYARROW_PYTHON")
        reader = None
        if python:
            env = dict(os.environ, HF_HUB_OFFLINE="1", HF_DATASETS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
            reader = result([python, "-B", __file__, "--pyarrow", name], env=env)
            before["convert_jsonl_to_parquet_pyarrow"] = summary(
                {"rows": ROWS["scalar"], "bytes": reader["convert_bytes"], "write_ns": reader["convert_ns"]},
                python=reader["python"], pyarrow=reader["pyarrow"])
            load.append(load_average())
    after["load_average_1m"] = load
    _, small, large = (run["live"][2] for run in streams)
    checks = [
        {"name": "Decoded rows", "passed": convert["rows"] == ROWS["scalar"],
         "detail": "Every round decodes the file and compares the row count and the exact reward sum with the run. "
                   "Field-by-field equality is covered by the crate's tests."},
        {"name": "Bounded memory", "passed": large < small * 1.25,
         "detail": f"Peak physical footprint was {small} bytes for {STREAM_ROWS[1]} rows and {large} bytes "
                   f"for {STREAM_ROWS[-1]} rows of 1 KiB observations."},
    ]
    if reader:
        hub = reader["datasets"]
        checks.append({"name": "PyArrow opens the files", "passed": reader["same_values"]
                       and reader["binary_formats_agree"] and reader["row_groups"] == -(-ROWS["scalar"] // GROUP_ROWS)
                       and reader["metadata"] == {"wasmer.replay.table": "trajectory", "wasmer.replay.version": "1"},
                       "detail": f"PyArrow {reader['pyarrow']} rebuilt all columns from the JSON Lines and found equal "
                                 "values. The Arrow and Parquet files of the binary run were equal."})
        if hub:
            checks.append({"name": "Hugging Face datasets loads Parquet", "passed": hub["rows"] == ROWS["scalar"]
                           and hub["first_row_matches"],
                           "detail": f"datasets {hub['version']} loaded {hub['rows']} rows offline with no glue code."})
    not_run = "" if reader else " PyArrow and datasets checks: NOT RUN, no interpreter was given."
    save("RL-19", __file__, before, after, checks,
         "One process per case. Scalar: 200 recorded episodes of 1,000 steps on the real episode.wat guest. Binary: "
         "20 such episodes with synthetic, incompressible 1 KiB observations, the worst case for compression. Each "
         f"round writes the in-memory run to a new file, then decodes every row. One warm-up and {ROUNDS} timed rounds, "
         "so p99 is the slowest round. No fsync. JSON Lines is the existing episode format for scalars and one base64 "
         "line per step for binary. The tape is wlk-record's Recorder with export; it has no episode, seed or time. "
         "Stream cases write generated rows and hold no source run. This check first failed (218 MB for 100,000 "
         "rows, 618 MB for 400,000) and led to the buffer fix in EC-444. After the fix it failed again when it compared "
         "100,000 with 1,600,000 rows (210 and 326 MB), because 100,000 rows do not fill two row groups. It now compares "
         "400,000 with 1,600,000 rows under the same 25% limit. The unfixed code would still fail it (634 and 1,879 MB). The PyArrow case does the same JSON Lines to "
         "Parquet conversion with 5 timed rounds after imports. Nine other builds shared the machine: see "
         "load_average_1m, taken before, after the Rust cases and at the end." + not_run)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--pyarrow"]:
        pyarrow_child(Path(sys.argv[2]))
    else:
        main()
