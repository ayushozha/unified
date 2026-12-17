"""Run Sierra tau-bench test actions in a private sandbox, with driver-supplied user messages."""

import argparse
import io
import json
import os
import sys
import tarfile
import zipfile
from pathlib import Path, PurePosixPath

from pinned import Asset, unique_fields

REVISION = "59a200c6d575d595120f1cb70fea53cef0632f6b"
ARCHIVE = Asset(
    "tau-bench.tar.gz",
    f"https://codeload.github.com/sierra-research/tau-bench/tar.gz/{REVISION}",
    6836498,
    "03ba20e51590dd5f117bcb8b209f02c90035a44a0d2456da21b20eed6cf2322c",
)
BUNDLE = "validation"
SPLITS = {"retail": 115, "airline": 50}
MAX_STEPS = 64
MAX_BYTES = 128 * 1024
MAX_BATCH = 8
GUEST = Path(__file__).with_name("guest_tau.py")


def package(cache):
    bundle = io.BytesIO()
    with (
        zipfile.ZipFile(bundle, "w") as out,
        tarfile.open(fileobj=io.BytesIO(ARCHIVE.read(cache)), mode="r:gz") as src,
    ):
        for item in src:
            path = item.name.partition("/")[2]
            if not item.isfile() or ".." in PurePosixPath(path).parts:
                continue
            if path == "tau_bench/types.py" or (
                path.startswith("tau_bench/envs/")
                and path.endswith((".py", ".json", ".md"))
                and path != "tau_bench/envs/user.py"
                and not path.endswith(("tasks.py", "tasks_train.py", "tasks_dev.py"))
            ):
                out.writestr(path, src.extractfile(item).read())
        out.writestr("tau_bench/__init__.py", b"")
        out.writestr("tau_bench/envs/user.py", Path(__file__).with_name("replay_user.py").read_bytes())
    return bundle.getvalue()


def install(execute, cache):
    execute(
        """import io, zipfile
with zipfile.ZipFile(io.BytesIO(sys.stdin.buffer.read())) as archive:
    archive.extractall('/workspace')
""",
        package(cache),
    )


def validate(item):
    if (
        not isinstance(item, dict)
        or not isinstance(item.get("name"), str)
        or not isinstance(item.get("kwargs"), dict)
    ):
        raise TypeError("expected tool name and arguments")
    fields = {"name", "kwargs"}
    kwargs = item["kwargs"]
    if item["name"] == "respond":
        fields.add("reply")
        if (
            set(kwargs) != {"content"}
            or not isinstance(kwargs["content"], str)
            or not isinstance(item.get("reply"), str)
        ):
            raise ValueError("a response needs a message and a simulator reply")
    elif item["name"] == "calculate":
        expression = kwargs.get("expression")
        if not isinstance(expression, str) or len(expression) > 128 or "**" in expression:
            raise ValueError("unsupported calculator expression")
    if set(item) != fields:
        raise ValueError("unexpected fields in action")


def request(domain, index, steps=None):
    if domain not in SPLITS or type(index) is not int or not 0 <= index < SPLITS[domain]:
        raise ValueError("test index outside domain")
    info = {"domain": domain, "index": index}
    if steps is None:
        return dict(info, operation="setup")
    if not isinstance(steps, list) or not 1 <= len(steps) <= MAX_STEPS:
        raise ValueError("expected a nonempty bounded transcript")
    for item in steps:
        validate(item)
    return dict(info, operation="replay", steps=steps)


def run(execute, requests):
    if not 1 <= len(requests) <= MAX_BATCH:
        raise ValueError("invalid batch")
    if any(job != request(job["domain"], job["index"], job.get("steps")) for job in requests):
        raise ValueError("invalid request")
    data = json.dumps(requests, allow_nan=False).encode()
    if len(data) > MAX_BYTES:
        raise ValueError("transcript batch too large")
    outputs = json.loads(execute(GUEST.read_text(), data))
    if not isinstance(outputs, list) or len(outputs) != len(requests):
        raise RuntimeError("incomplete guest results")
    for job, out in zip(requests, outputs, strict=True):
        if job["operation"] == "setup":
            if out["count"] != SPLITS[job["domain"]]:
                raise RuntimeError("unexpected split size")
        elif (
            set(out) != {"done", "observations", "reward"}
            or type(out["done"]) is not bool
            or not isinstance(out["observations"], list)
            or not all(isinstance(s, str) for s in out["observations"])
            or len(out["observations"]) != len(job["steps"])
            or isinstance(out["reward"], bool)
            or (out["reward"] not in (0.0, 1.0) if out["done"] else out["reward"] is not None)
        ):
            raise RuntimeError("invalid replay result")
    return outputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "setup", "simulator", "replay", "grade"))
    parser.add_argument("cache", type=Path)
    parser.add_argument("domain", choices=SPLITS, nargs="?")
    parser.add_argument("index", type=int, nargs="?")
    args = parser.parse_args()
    if args.mode == "prepare":
        from wheels import prepare

        ARCHIVE.prepare(args.cache)
        prepare(BUNDLE, Path(os.environ["WASMER_RL_WHEELS"]))
        return
    from wasix_image import python_image

    steps = None
    if args.mode not in ("setup", "simulator"):
        data = sys.stdin.buffer.read(MAX_BYTES + 1)
        if len(data) > MAX_BYTES:
            raise ValueError("transcript too large")
        steps = json.loads(data, object_pairs_hook=unique_fields)
        if steps is None:
            raise ValueError("missing transcript")
    job = request(args.domain, args.index, steps)
    with python_image(BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        install(execute, args.cache)
        result = run(execute, [job])[0]
    if args.mode == "grade" and not result["done"]:
        raise ValueError("unfinished episode")
    if args.mode == "setup":
        result = result["agent"]
    elif args.mode == "simulator":
        result = result["simulator"]
    print(json.dumps(result))


if __name__ == "__main__":
    main()
