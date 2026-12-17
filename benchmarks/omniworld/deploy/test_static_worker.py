import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from unittest.mock import patch

import pytest
import static_worker as worker


def binary(folder):
    exe = folder / worker.BINARY
    exe.write_bytes(b"\x7fELF\x02\x01" + bytes(10) + b"\x03\0" + (62).to_bytes(2, "little"))
    return exe


TARGET = "x86_64-unknown-linux-gnu"


@pytest.mark.parametrize("info", ["LOAD INTERP", "  (NEEDED) LOAD", ""])
def test_fail_unlinked_or_dynamic(tmp_path, info, monkeypatch):
    monkeypatch.setattr(shutil, "which", lambda name: "readelf")
    with (
        patch.object(subprocess, "check_output", return_value=info),
        pytest.raises(ValueError, match="static"),
    ):
        worker.verify_binary(binary(tmp_path), TARGET)


def test_wrong_arch_and_format(tmp_path):
    exe = binary(tmp_path)
    with pytest.raises(ValueError, match="64-bit"):
        worker.verify_binary(exe, "aarch64-unknown-linux-gnu")
    exe.write_bytes(b"MZ")
    with pytest.raises(ValueError, match="64-bit"):
        worker.verify_binary(exe, TARGET)


@pytest.fixture
def inputs(tmp_path, monkeypatch):
    root = tmp_path / "inputs"
    root.mkdir()
    (root / worker.MODULE).write_text("wasm")
    for d in worker.DIRECTORIES:
        (root / d).mkdir()
        (root / d / "data").write_bytes(b"guest")
    (root / "extension-cache").mkdir()
    (root / "old.wasmu").write_bytes(b"old")
    monkeypatch.setattr(worker, "verify_binary", lambda *_: None)
    return root


def test_copies_only_runtime_and_read_only_inputs(tmp_path, inputs):
    out = tmp_path / "scratch bundle"
    worker.package(TARGET, binary(tmp_path), inputs, out)
    manifest = json.loads((out / "manifest.json").read_text())
    assert manifest["target"] == TARGET
    assert set(manifest["sha256"]) == {
        worker.BINARY,
        "slurm.sh",
        "Apptainer.def",
        f"fixtures/{worker.MODULE}",
        *(f"fixtures/{d}/data" for d in worker.DIRECTORIES),
    }
    for key, value in manifest["sha256"].items():
        assert hashlib.sha256((out / key).read_bytes()).hexdigest() == value
    with pytest.raises(FileExistsError):
        worker.package(TARGET, binary(tmp_path), inputs, out)


@pytest.mark.parametrize("bad", ["missing", "link", "compiled", "recursive"])
def test_invalid_fixture_is_not_published(tmp_path, inputs, bad):
    out = tmp_path / "image"
    directory = inputs / worker.DIRECTORIES[-1]
    if bad == "missing":
        (inputs / worker.MODULE).unlink()
    if bad == "link":
        (directory / "other").symlink_to(inputs / worker.MODULE)
    if bad == "compiled":
        (directory / "mutable.wasmu").touch()
    if bad == "recursive":
        out = directory / "nested"
    with pytest.raises((ValueError, OSError)):
        worker.package(TARGET, binary(tmp_path), inputs, out)
    assert not out.exists()


@pytest.fixture
def launch(tmp_path, inputs):
    out = tmp_path / "shared cluster folder"
    worker.package(TARGET, binary(tmp_path), inputs, out)
    for name in ["srun", "apptainer"]:
        path = tmp_path / name
        path.write_text('#!/bin/sh\nprintf "%s\\0" "$@"\n')
        path.chmod(0o700)

    def invoke(*args, threads="2"):
        return subprocess.run(
            [out / "slurm.sh", *args],
            env={
                "PATH": f"{tmp_path}:/usr/bin:/bin",
                "SLURM_CPUS_PER_TASK": threads,
                "UNRELATED_PRIVATE_VALUE": "omitted",
            },
            capture_output=True,
            check=False,
        )

    return invoke, out


def test_native_and_container_plan_without_submitting(launch, tmp_path):
    invoke, out = launch
    native = invoke()
    assert native.returncode == 0
    args = native.stdout.decode().split("\0")[:-1]
    assert args[:6] == [
        "--nodes=1",
        "--ntasks=1",
        "--exact",
        "--cpus-per-task=2",
        "--input=0",
        "--export=NONE",
    ]
    assert args[6:8] == ["/usr/bin/env", "-i"]
    assert "UNIFIED_OMNI_SCRATCH=/tmp" in args
    assert f"UNIFIED_OMNI_FIXTURES={out}/fixtures" in args
    assert args[-2:] == [str(out / worker.BINARY), "--chronolab"]
    sif = tmp_path / "demo image.sif"
    sif.touch()
    image = invoke(sif)
    assert image.returncode == 0
    actual = image.stdout.decode().split("\0")[:-1]
    assert actual[:6] == args[:6]
    assert actual[6:8] == ["/bin/sh", "-ec"]
    assert actual[9:13] == ["unified-apptainer", str(tmp_path / "apptainer"), "--cleanenv", "--containall"]
    assert actual[-3:] == [str(sif), "/" + worker.BINARY, "--chronolab"]
    assert "omitted" not in args + actual


@pytest.mark.parametrize("code", [0, 71])
def test_container_workdir_is_private_on_the_compute_node_and_always_removed(launch, tmp_path, code):
    invoke, _ = launch
    image = tmp_path / "worker image.sif"
    image.touch()
    # Emulate the exact boundary between the submitter and the single task.
    (tmp_path / "srun").write_text('#!/bin/sh\nshift 6\nexec /usr/bin/env -i PATH=/usr/bin:/bin "$@"\n')
    (tmp_path / "apptainer").write_text(
        f"""#!/bin/sh
set -eu
test "$1" = exec && test "$2" = --workdir || exit 13
test -d "$3" || exit 14
test "$(ls -ld "$3" | cut -c 1-10)" = drwx------ || exit 15
mkdir "$3/tmp"
printf '%s\\n' "$3"
exit {code}
"""
    )
    first, second = invoke(image), invoke(image)
    assert first.returncode == second.returncode == code
    assert first.stdout and first.stdout != second.stdout
    assert all(not Path(row.stdout.decode().strip()).exists() for row in (first, second))


def test_reject_bad_scheduler_arguments(launch, tmp_path):
    invoke, _ = launch
    for result in [
        invoke("x", "y"),
        invoke("--extra"),
        invoke(tmp_path / "missing"),
        invoke(threads="0"),
        invoke(threads="1 + 2"),
    ]:
        assert result.returncode != 0 and not result.stdout


@pytest.mark.skipif("UNIFIED_INCIDENT_WORKER" not in os.environ, reason="requires release binary")
def test_private_scratch_lifetime_and_invalid_root(tmp_path, monkeypatch):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from chronolab_worker import IncidentWorker, WorkerFault

    fixtures = Path(os.environ["UNIFIED_OMNI_FIXTURES"])
    private = tmp_path / "readonly"
    private.mkdir()
    for filename in (worker.MODULE, *worker.DIRECTORIES):
        (private / filename).symlink_to(fixtures / filename)
    scratch = tmp_path / "compile"
    monkeypatch.setenv("UNIFIED_OMNI_FIXTURES", str(private))
    monkeypatch.setenv("UNIFIED_OMNI_SCRATCH", str(scratch))
    with pytest.raises(WorkerFault):
        IncidentWorker(timeout=20)
    assert not scratch.exists()
    scratch.mkdir()
    private.chmod(0o500)
    try:
        with IncidentWorker(timeout=300) as guest:
            assert guest.stats()["saved"] == 0
            [work] = scratch.iterdir()
            assert work.stat().st_mode & 0o077 == 0
            assert any(work.glob("*.wasmu")) and (work / "extension-cache").is_dir()
        assert not list(scratch.iterdir())
        assert {x.name for x in private.iterdir()} == {worker.MODULE, *worker.DIRECTORIES}
    finally:
        private.chmod(0o700)
