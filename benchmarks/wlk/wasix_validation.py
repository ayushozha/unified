"""Compare per-record construction and reuse of a strict Pydantic TypeAdapter."""

import json

from measure import save
from wasix_trials import image, trial

COUNT = 257
SOURCE = """
import json, sys
from time import perf_counter_ns
from typing import Annotated
from pydantic import Field, TypeAdapter, ValidationError

schema = list[Annotated[int, Field(strict=True, ge=0)]]
adapter = TypeAdapter(schema) if reuse else None
times, results = [], []
for raw in json.load(sys.stdin):
    start = perf_counter_ns()
    validator = adapter if reuse else TypeAdapter(schema)
    try:
        results.append(validator.validate_json(raw))
    except ValidationError as err:
        results.append(err.errors(include_input=False, include_url=False)[0]["type"])
    times.append(perf_counter_ns() - start)
print(json.dumps([times, results]))
"""

if __name__ == "__main__":
    rows, expected = [], []
    for i in range(COUNT):
        raw, result = [
            ("[", "json_invalid"),
            (json.dumps([str(i)]), "int_type"),
            (json.dumps([-i]), "greater_than_equal"),
            (json.dumps([0, i, i * 3]), [0, i, i * 3]),
        ][i % 4]
        rows.append(raw)
        expected.append(result)
    payload = json.dumps(rows).encode()
    with image("validation") as run:
        before = trial(run, "reuse = False\n" + SOURCE, payload, expected)
        after = trial(run, "reuse = True\n" + SOURCE, payload, expected)
    save(
        "LNG-06",
        __file__,
        before,
        after,
        [
            {
                "name": "Validation parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Checked {COUNT} outcomes per path, including valid, malformed and out-of-range inputs.",
            }
        ],
        "One interpreter per mode with the same prepared WASMER_RL_WHEELS cache and WASMER_TEST_FILES. "
        "Time guest validation and error extraction, including construction for the per-row path. "
        "The warm distribution excludes the first record. Host footprint and RSS are measured after return. "
        "Peak memory and compression are unmeasured.",
    )
