"""Compare a verified copy of pinned assets with restoring one canonical tar."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary
from python_world import footprint

IMAGES = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))
import mirror
from wheels import verify

BUNDLES = sorted(p.stem for p in IMAGES.glob("*.json"))
REPEATS = 3


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def trial(mode, archive):
    if mode not in ("copy", "tar"):
        raise ValueError(mode)
    roots = {
        mirror.CACHE: Path(os.environ["WASMER_RL_WHEELS"]),
        mirror.FIXTURES: Path(os.environ["WASMER_TEST_FILES"]),
    }
    start = footprint()
    events = pressure()
    t = perf_counter_ns()
    files = mirror.inventory(BUNDLES)
    setup = perf_counter_ns() - t
    times = []
    for _ in range(REPEATS):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "image"
            t = perf_counter_ns()
            if mode == "tar":
                mirror.install(BUNDLES, archive, dest)
            else:
                for name, spec in files.items():
                    top, relative = name.split("/", 1)
                    target = dest / name
                    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                    target.write_bytes(verify(name, spec, (roots[top] / relative).read_bytes()))
            times.append(perf_counter_ns() - t)
            live = footprint()
            actual = {p.relative_to(dest).as_posix(): digest(p) for p in dest.rglob("*") if p.is_file()}
            if actual != {n: v["sha256"] for n, v in files.items()}:
                raise ValueError("installed file set or digest mismatch")
    return {
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
        "setup_ns": setup,
        "start": start,
        "live": live,
        "host_events": {k: v - events[k] for k, v in pressure().items()},
    }


def summary(rows):
    return {
        **step_summary(rows),
        "host_events": [x["host_events"] for x in rows],
        "installs": len(rows) * REPEATS,
    }


def main():
    if sys.argv[1:]:
        print(json.dumps(trial(sys.argv[1], Path(sys.argv[2]))))
        return
    with tempfile.TemporaryDirectory() as tmp:
        archive = Path(tmp) / "mirror.tar"
        begin = perf_counter_ns()
        mirror.pack(
            BUNDLES, Path(os.environ["WASMER_RL_WHEELS"]), Path(os.environ["WASMER_TEST_FILES"]), archive
        )
        build = perf_counter_ns() - begin
        sha = digest(archive)
        mirror.read_archive(BUNDLES, archive)
        control, restored = [], []
        for mode in ("copy", "tar", "tar", "copy"):
            child = subprocess.check_output([sys.executable, "-B", __file__, mode, archive], timeout=300)
            (control if mode == "copy" else restored).append(json.loads(child))
        files = mirror.inventory(BUNDLES)
        after = summary(restored)
        after.update(
            build_ns=build,
            sha256=sha,
            archive_bytes=archive.stat().st_size,
            bundles=BUNDLES,
            files=len(files),
            payload_bytes=sum(r["size"] for r in files.values()),
        )
        save(
            "INF-04",
            __file__,
            summary(control),
            after,
            [
                {
                    "name": "Closed file set",
                    "passed": all(len(r["warm"]) == REPEATS - 1 for r in control + restored),
                    "detail": f"Reopened each of {len(files)} members and checked its SHA-256 after every fresh installation. No unlisted files allowed.",
                },
                {
                    "name": "Unchanged archive",
                    "passed": sha == digest(archive),
                    "detail": "The verified input tar retained its digest after all trials.",
                },
            ],
            "Fresh host processes in directory, archive, archive, directory order. Both paths install the same pinned files into new private storage, including size and digest checks. Report inventory setup and separate one-time tar creation. Timed installs include writing files, with no fsync. Reopening installed bytes, process launch and cleanup excluded. Warm samples may benefit from filesystem caching. Final process memory after the last install. No network, guest execution, model calls or registry latency included.",
        )


if __name__ == "__main__":
    main()
