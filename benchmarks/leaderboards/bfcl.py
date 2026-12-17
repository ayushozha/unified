"""BFCL v4 decoded Python function calls and relevance judgments, offline."""

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path

from pinned import Asset, grade_batches, read_predictions

MANIFEST = json.loads(Path(__file__).with_name("bfcl_v4.json").read_text())
REVISION = MANIFEST["revision"]
SOURCE = f"https://raw.githubusercontent.com/ShishirPatil/gorilla/{REVISION}/berkeley-function-call-leaderboard/bfcl_eval"
ASSETS = {
    name: Asset(name, f"{SOURCE}/{entry['path']}", entry["size"], entry["sha256"])
    for name, entry in MANIFEST["files"].items()
}
BUNDLE = "python313"
GUEST = Path(__file__).with_name("guest_bfcl.py")
COUNT = sum(entry["count"] for entry in MANIFEST["datasets"].values())
BATCH = 128
MAX_CALLS = 32


def read(cache, name):
    rows = [json.loads(line) for line in ASSETS[name].read(cache).splitlines()]
    result = {r["id"]: r for r in rows}
    if len(result) != len(rows):
        raise ValueError("duplicate task ID")
    return result


def tasks(cache):
    rows = []
    for category, entry in MANIFEST["datasets"].items():
        source = read(cache, entry["tasks"])
        targets = read(cache, entry["answers"]) if "answers" in entry else None
        if len(source) != entry["count"] or (targets is not None and source.keys() != targets.keys()):
            raise ValueError("task and answer mismatch")
        for ident, row in source.items():
            row["category"] = category
            row["target"] = targets[ident]["ground_truth"] if targets is not None else None
            # IDs like "irrelevance_0" and category ordering give away abstentions.
            row["id"] = hashlib.sha256(f"{REVISION}/{ident}".encode()).hexdigest()
            rows.append(row)
    if len({r["id"] for r in rows}) != COUNT:
        raise ValueError("duplicate sample")
    return sorted(rows, key=lambda row: row["id"])


def prompts(rows):
    for row in rows:
        yield {key: row[key] for key in ("id", "question", "function")}


def sample(row, calls):
    return (row["category"], row["function"], row["target"], calls)


def join(rows, stream):
    submissions = read_predictions(stream, (r["id"] for r in rows), key="id", limit=16 * 1024)
    jobs = []
    for task, row in zip(rows, submissions, strict=True):
        calls = row.get("calls")
        if (
            set(row) != {"id", "calls"}
            or not isinstance(calls, list)
            or len(calls) > MAX_CALLS
            or any(
                not isinstance(c, dict)
                or len(c) != 1
                or not next(iter(c))
                or not isinstance(next(iter(c.values())), dict)
                for c in calls
            )
        ):
            raise ValueError("expected a list of decoded calls, each with one name and an argument object")
        jobs.append(sample(task, calls))
    return jobs


def install(execute, cache):
    # Preserve the pinned checker functions. Only replace its import prelude:
    # no provider clients or Java / JS converters are needed for native Python calls.
    _, marker, body = ASSETS["bfcl-ast.py"].read(cache).partition(b"#### Constants ####")
    if not marker:
        raise ValueError("unrecognized BFCL source")
    module = (
        ASSETS["bfcl-enums.py"].read(cache)
        + b"""
import re
from types import SimpleNamespace
MODEL_CONFIG_MAPPING = {'native': SimpleNamespace(underscore_to_dot=False)}
"""
        + marker
        + body
    )
    execute("with open('/workspace/checker.py','xb') as f: f.write(sys.stdin.buffer.read())", module)


def score(execute, jobs, batch=BATCH):
    return grade_batches(execute, GUEST, jobs, batch, maximum=BATCH, allow_unscored=True)


def report(rows, grades):
    by_category = {}
    for row, grade in zip(rows, grades, strict=True):
        counts = by_category.setdefault(row["category"], {"correct": 0, "total": 0, "unscored": 0})
        counts["total"] += 1
        counts["unscored"] += grade is None
        counts["correct"] += grade is True
    for counts in by_category.values():
        counts["accuracy"] = None if counts["unscored"] else counts["correct"] / counts["total"]
    return {
        "revision": REVISION,
        "categories": by_category,
        "verdicts": {r["id"]: g for r, g in zip(rows, grades, strict=True)},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "export", "grade"))
    parser.add_argument("cache", type=Path)
    args = parser.parse_args()
    if args.mode == "prepare":
        from wheels import prepare

        for asset in ASSETS.values():
            asset.prepare(args.cache)
        prepare(BUNDLE, Path(os.environ["WASMER_RL_WHEELS"]))
        return
    rows = tasks(args.cache)
    if args.mode == "export":
        for task in prompts(rows):
            print(json.dumps(task))
        return

    from wasix_image import python_image

    jobs = join(rows, sys.stdin.buffer)
    with python_image(BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        install(execute, args.cache)
        grades = score(execute, jobs)
    print(json.dumps(report(rows, grades)))
    if None in grades:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
