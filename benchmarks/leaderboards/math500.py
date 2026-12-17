"""Prepare, export or privately grade OpenAI's MATH-500 split in an offline Python guest."""

import argparse
import io
import json
import os
import sys
import tarfile
import zipfile
from pathlib import Path

from pinned import Asset, read_predictions

REVISION = "7ecc794703b2877f63226f2477a49b34f9b25163"
RAW = f"https://raw.githubusercontent.com/openai/prm800k/{REVISION}/prm800k/grading"
DATA = Asset(
    "math500.jsonl",
    f"https://media.githubusercontent.com/media/openai/prm800k/{REVISION}/prm800k/math_splits/test.jsonl",
    446564,
    "35dc41080a3680858b27fa7e0533d2d547825316fc5dafe5d316f4ccc5a06132",
)
GRADER = Asset(
    "prm.grader.py",
    f"{RAW}/grader.py",
    8101,
    "9e8bbb6f504ee0d8068e1eca031d78174f1c925cfec391996fdf45c21bb016a9",
)
NORMALIZE = Asset(
    "prm.math_normalize.py",
    f"{RAW}/math_normalize.py",
    4598,
    "13998bf8c35bdc8a76868c84e1704a78567e2552557fda69027cc186568d3a4d",
)
LATEX = Asset(
    "pylatexenc-2.10.tar.gz",
    "https://files.pythonhosted.org/packages/5d/ab/34ec41718af73c00119d0351b7a2531d2ebddb51833a36448fc7b862be60/pylatexenc-2.10.tar.gz",
    162597,
    "3dd8fd84eb46dc30bee1e23eaab8d8fb5a7f507347b23e5f38ad9675c84f40d3",
)
MAX_ANSWER = 256
COUNT = 500
BATCH = COUNT
GUEST = Path(__file__).with_name("guest_math500.py")


def tasks(cache):
    rows = [json.loads(line) for line in DATA.read(cache).splitlines()]
    if len(rows) != COUNT or len({r["unique_id"] for r in rows}) != COUNT:
        raise ValueError("unexpected task split")
    return rows


def prompts(rows):
    for row in rows:
        yield {k: row[k] for k in ("unique_id", "problem")}


def join(rows, stream):
    guesses = read_predictions(stream, (r["unique_id"] for r in rows), limit=4096)
    pairs = []
    for row, task in zip(guesses, rows, strict=True):
        answer = row.get("answer")
        if (
            set(row) != {"unique_id", "answer"}
            or not isinstance(answer, str)
            or len(answer.encode()) > MAX_ANSWER
        ):
            raise ValueError("expected ID and a bounded final answer")
        pairs.append((answer, task["answer"]))
    return pairs


def package(cache):
    """Copy verified Python sources to an in-memory zip. Never install or run them on the host."""
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as dest:
        dest.writestr("grading/__init__.py", b"")
        dest.writestr("grading/grader.py", GRADER.read(cache))
        dest.writestr("grading/math_normalize.py", NORMALIZE.read(cache))
        with tarfile.open(fileobj=io.BytesIO(LATEX.read(cache)), mode="r:gz") as src:
            for item in src:
                if (
                    item.isfile()
                    and item.name.startswith("pylatexenc-2.10/pylatexenc/")
                    and item.name.endswith(".py")
                ):
                    dest.writestr(item.name.split("/", 1)[1], src.extractfile(item).read())
    return data.getvalue()


def install(execute, cache):
    execute("with open('/workspace/grader.zip','xb') as f: f.write(sys.stdin.buffer.read())", package(cache))


def score(execute, pairs, batch=BATCH):
    if not 1 <= batch <= BATCH or not pairs:
        raise ValueError("empty or invalid batch")
    source = GUEST.read_text()
    results = []
    for pos in range(0, len(pairs), batch):
        chunk = pairs[pos : pos + batch]
        outputs = json.loads(execute(source, json.dumps(chunk).encode()))
        if (
            not isinstance(outputs, list)
            or len(outputs) != len(chunk)
            or not all(type(v) is bool or v is None for v in outputs)
        ):
            raise RuntimeError("unexpected grader output")
        results.extend(outputs)
    return results


def report(rows, verdicts):
    if len(rows) != len(verdicts) or not rows:
        raise ValueError("incomplete grades")
    correct = verdicts.count(True)
    pending = verdicts.count(None)
    return {
        "revision": REVISION,
        "total": len(rows),
        "correct": correct,
        "unscored": pending,
        "accuracy": None if pending else correct / len(rows),
        "verdicts": {r["unique_id"]: v for r, v in zip(rows, verdicts, strict=True)},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "export", "grade"))
    parser.add_argument("cache", type=Path)
    args = parser.parse_args()
    if args.mode == "prepare":
        from wheels import prepare

        for asset in (DATA, GRADER, NORMALIZE, LATEX):
            asset.prepare(args.cache)
        prepare("math", Path(os.environ["WASMER_RL_WHEELS"]))
        return
    rows = tasks(args.cache)
    if args.mode == "export":
        for task in prompts(rows):
            print(json.dumps(task))
        return

    from wasix_image import python_image

    pairs = join(rows, sys.stdin.buffer)
    with python_image("math", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        install(execute, args.cache)
        result = report(rows, score(execute, pairs))
    print(json.dumps(result))
    if result["unscored"]:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
