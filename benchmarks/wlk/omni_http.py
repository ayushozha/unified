"""Measure complete in-memory HTTP turns from the Rust OmniWorld host."""

import hashlib

from measure import save
from omni_trial import measure

COUNT = 257
TEST = "http::measure_http"
TARGET_NS = 20_000


def run(mode, digest):
    fastapi, flask = [measure(TEST, f"{mode}-{app}", COUNT, digest) for app in ("fastapi", "flask")]
    return dict(fastapi, flask=flask, framework="fastapi")


if __name__ == "__main__":
    expected = hashlib.sha256()
    for i in range(COUNT):
        expected.update((201).to_bytes(2, "big"))
        expected.update(bytes((i + j * 17) % 256 for j in range(24)))
    before, after = [run(mode, expected.hexdigest()) for mode in ("text", "memory")]
    for row in [after, after["flask"]]:
        row["median_under_20us"] = row["warm_step_ns"]["p50"] < TARGET_NS
    save(
        "LNG-21",
        __file__,
        before,
        after,
        [
            {
                "name": "POST status and bytes",
                "passed": before["sha256"]
                == after["sha256"]
                == before["flask"]["sha256"]
                == after["flask"]["sha256"]
                == expected.hexdigest(),
                "detail": f"Compared 201 and all 24 body bytes for {COUNT} requests per application and transport.",
            }
        ],
        "Prepare the pinned image per benchmarks/wlk/omni_http.md. Use one process per application and "
        "transport. FastAPI is the top-level series. Flask appears under flask. Compare the text guest "
        "command with the bounded memory interface. Include dispatch, framework routing, status and body "
        "handling. Exclude interpreter boot, imports and verification. Sample host memory at entry and "
        "after the final request. Peak memory and compression are unmeasured. PASS describes correctness. "
        "Report the sub-20 microsecond median goal separately for each framework.",
    )
