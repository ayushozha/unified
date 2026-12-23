"""Compare loading an environment from the registry with loading its loose files."""

import json
import subprocess
from statistics import median

from measure import ROOT, distribution, save, trial

WORKSPACE = ROOT / "vendor/wasmer-next"
PACKAGE = "wasmer-env-registry"
MODES = ("wat", "wasm", "registry")
ROUNDS = 9
# Name, 64 KiB pages of extra module data, loads per process.
SIZES = (("small", 0, 201), ("8 MiB", 128, 21))
VERSIONS = (1, 100, 1000)
INDEX_REPEATS = 101


def load():
    return subprocess.check_output(["sysctl", "-n", "vm.loadavg"], text=True).split()[1]


def summary(runs):
    out = {
        "cold_ns": distribution(r["total"][0] for r in runs),
        "warm_ns": distribution(t for r in runs for t in r["total"][1:]),
        "median_memory_bytes": {
            stage: {key: median(r[stage][i] for r in runs)
                    for i, key in enumerate(("ri_phys_footprint", "rss"))}
            for stage in ("start", "live")
        },
    }
    for part in ("resolve", "load"):
        if runs[0][part]:
            out[f"cold_{part}_ns"] = distribution(r[part][0] for r in runs)
            out[f"warm_{part}_ns"] = distribution(t for r in runs for t in r[part][1:])
    return out


def main():
    load_before = load()
    direct, registry, checks = {}, {}, []
    for name, pages, repeats in SIZES:
        runs = {mode: [] for mode in MODES}
        for i in range(ROUNDS):
            # Rotate the order so that no mode always runs first.
            for mode in MODES[i % 3:] + MODES[:i % 3]:
                runs[mode].append(trial(PACKAGE, "measure_load", integration="measure",
                                        workspace=WORKSPACE, REGISTRY_MODE=mode,
                                        REGISTRY_DATA_PAGES=pages, REGISTRY_REPEATS=repeats))
        direct[name] = {mode: summary(runs[mode]) for mode in ("wat", "wasm")}
        registry[name] = summary(runs["registry"])
        registry[name]["package_bytes"] = runs["registry"][0]["package_bytes"]
        digests = {bytes(r["sha256"]).hex() for rows in runs.values() for r in rows}
        checks.append({
            "name": f"Same episodes ({name})", "passed": len(digests) == 1,
            "detail": f"Every process reset and stepped {repeats} freshly loaded worlds. "
                      f"All {ROUNDS * len(MODES)} processes gave the transition SHA-256 {sorted(digests)}."})
    index = {}
    for versions in VERSIONS:
        result = trial(PACKAGE, "measure_index", integration="measure", workspace=WORKSPACE,
                       REGISTRY_VERSIONS=versions, REGISTRY_REPEATS=INDEX_REPEATS)
        index[str(versions)] = distribution(result["resolve"])
        publish = distribution(result["publish"])
    registry["resolve_ns_by_versions"] = index
    registry["publish_ns"] = publish
    registry["load_average_1m"] = {"before": load_before, "after": load()}
    save("RL-20", __file__, direct, registry, checks,
         f"{ROUNDS} fresh release processes per mode and size, in rotating order. A sample opens the source, "
         "compiles the environment and its verifier and creates one world. Running the world is outside the "
         "timer. 'wat' reads the loose WAT files as the repo does today, 'wasm' reads the same modules already "
         "converted, 'registry' opens the registry, resolves ^1, verifies the package and compiles it. Cold is "
         "the first sample in a process. The files were written moments earlier, so cold does not include "
         "reading from the disk. resolve_ns_by_versions reads one index file with that many versions. "
         f"publish_ns covers {INDEX_REPEATS} publishes with full disk syncs into a growing index. "
         "Other builds were running on the machine, so tails are contended.")
    path = ROOT / "records/RL-20/02-experiment-and-benchmark.json"
    record = json.loads(path.read_text())
    record["competitor_comparisons"] = [
        {"name": name, "result": "NOT MEASURED",
         "reason": "Hosted service. This pass allows no network calls or downloads."}
        for name in ("Prime Intellect Environments Hub", "Hugging Face Hub")]
    path.write_text(json.dumps(record, indent=2) + "\n")


if __name__ == "__main__":
    main()
