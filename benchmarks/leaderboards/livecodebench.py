"""Prepare, export or grade the full LiveCodeBench Execution v2 split."""

import argparse
import io
import json
import os
import sys
from pathlib import Path

from pinned import Asset, grade_batches, read_predictions

REVISION = "ff6ea0e2a638001006ddcc41259eff23a4283fb2"
DATA = Asset(
    "lcb-v2.parquet",
    f"https://huggingface.co/datasets/livecodebench/execution-v2/resolve/{REVISION}/data/test-00000-of-00001.parquet",
    71483,
    "c54e4377642f689758c2ee8664457af1b95ba95813a18208003c7a5a1efa410f",
)
GUEST = Path(__file__).with_name("guest_livecodebench.py")
COUNT = 479
BUNDLE = "python313"


def tasks(cache):
    from pyarrow import parquet

    rows = (
        parquet.ParquetFile(io.BytesIO(DATA.read(cache)))
        .read(columns=["id", "code", "input", "output"], use_threads=False)
        .to_pylist()
    )
    if len(rows) != COUNT or len({r["id"] for r in rows}) != COUNT:
        raise ValueError("unexpected execution split")
    return rows


def prompts(rows):
    for task in rows:
        yield {k: task[k] for k in ("id", "code", "input")}


def join(rows, stream):
    submissions = read_predictions(stream, (r["id"] for r in rows), limit=4096, key="id")
    triples = []
    for row, task in zip(submissions, rows, strict=True):
        if set(row) != {"id", "answer"} or not isinstance(row["answer"], str):
            raise ValueError("expected sample id and answer string")
        triples.append((row["answer"], task["input"], task["output"]))
    return triples


def score(execute, triples, batch=COUNT):
    return grade_batches(execute, GUEST, triples, batch, maximum=COUNT)


def report(rows, grades):
    if not rows or len(rows) != len(grades):
        raise ValueError("missing execution grades")
    return {
        "revision": REVISION,
        "total": len(rows),
        "correct": sum(grades),
        "pass@1": 100 * sum(grades) / len(rows),
        "verdicts": {r["id"]: val for r, val in zip(rows, grades, strict=True)},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "export", "grade"))
    parser.add_argument("cache", type=Path)
    args = parser.parse_args()
    if args.mode == "prepare":
        from wheels import prepare

        DATA.prepare(args.cache)
        prepare(BUNDLE, Path(os.environ["WASMER_RL_WHEELS"]))
        return
    rows = tasks(args.cache)
    if args.mode == "export":
        for task in prompts(rows):
            print(json.dumps(task))
        return

    from wasix_image import python_image

    triples = join(rows, sys.stdin.buffer)
    with python_image(BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        print(json.dumps(report(rows, score(execute, triples))))


if __name__ == "__main__":
    main()
