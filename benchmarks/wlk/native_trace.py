"""Measure the real Linux x86-64 poll fixture through two release runners.

Build wlk-native with cargo +1.96 build --release --locked -p wlk-native
before and after the patch. In separate Linux guests, run
python3 native_trace.py --guest /path/to/wlk-native /path/to/fixtures/poll
after running crates/native/tests/fixtures/build.sh. Capture each WLK_RESULT
line, followed by WLK_HOST [footprint_bytes, rss_bytes] measured with Darwin
proc_pid_rusage of the corresponding VM at WLK_RESULT. Set WLK_TRACE_LOGS to
the folder with before.log and after.log, then run this script on the Mac.
"""

import hashlib
import json
import os
import re
import resource
import subprocess
import sys
import time
from pathlib import Path


def guest(binary, poll):
    expected = subprocess.check_output([poll], timeout=10)
    durations, traces = [], set()
    for _ in range(101):
        start = time.monotonic_ns()
        run = subprocess.run([binary, "--trace", poll], capture_output=True, check=True, timeout=10)
        durations.append(time.monotonic_ns() - start)
        if not expected or run.stdout != expected:
            raise ValueError("poll output differs from native Linux")
        calls = re.findall(rb"host object call 293 -> 0[^\r\n]*", run.stderr)
        if len(calls) != 1:
            raise ValueError(f"expected one successful x86-64 pipe2, got {calls}")
        traces.add(calls[0].decode())
    print("WLK_RESULT", json.dumps({
        "ns": durations, "traces": sorted(traces),
        "output_sha256": hashlib.sha256(expected).hexdigest(),
        "runner_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "linux_max_child_rss_kib": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss,
    }), flush=True)


def report():
    from measure import distribution, save

    def metrics(mode):
        log = (Path(os.environ["WLK_TRACE_LOGS"]) / f"{mode}.log").read_text()
        data = json.loads(log.split("WLK_RESULT ", 1)[1].splitlines()[0])
        footprint, rss = json.loads(log.split("WLK_HOST ", 1)[1].splitlines()[0])
        times = data.pop("ns")
        if len(times) != 101 or min(footprint, rss, *times) <= 0:
            raise ValueError("missing measurements")
        return dict(data, first_ns=times[0], warm_ns=distribution(times[1:]),
                    launches_per_second=round(1e11 / sum(times[1:]), 2),
                    vm_memory_bytes={"ri_phys_footprint": footprint, "rss": rss})

    old, new = metrics("before"), metrics("after")
    raw = "host object call 293 -> 0"
    checks = [
        {"name": "Fixture parity", "passed": old["output_sha256"] == new["output_sha256"],
         "detail": "Each launch matched the direct Linux fixture byte for byte."},
        {"name": "Trace parity", "passed": old["traces"] == [raw] and new["traces"] == [raw + " (Pipe2)"],
         "detail": "Every trace retained the numeric call and signed result."},
        {"name": "Distinct releases", "passed": old["runner_sha256"] != new["runner_sha256"],
         "detail": "The comparison used separate release binaries."},
    ]
    save("CI-01", __file__, old, new, checks,
         "One Linux x86-64 VM at a time on macOS, one emulated CPU. Rust 1.96 release. "
         "First launch then 100 traced poll launches including process and pipe setup. "
         "Host counters cover the whole VM at completion. Linux child RSS is separate. "
         "Emulation timings are diagnostic and cannot establish a native performance delta.",
         capability="ENG-13", toolchain="+1.96")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--guest"]:
        guest(*sys.argv[2:])
    else:
        report()
