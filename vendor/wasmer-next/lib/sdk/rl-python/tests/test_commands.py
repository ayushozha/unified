"""Exercise local WebC archives from the workspace's pinned wasmer-test-files."""

import hashlib
import json
import os
from pathlib import Path

import pytest
from wasmer_rl import World

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
BASH = ROOT / "integration/webc/wasmer--bash@1.0.25.webc"
UTILS = ROOT / "integration/webc/wasmer--coreutils@1.0.25.webc"
PYTHON = ROOT / "examples/python--python@3.13.5.webc"


def test_typed_exec_and_invalid_packages():
    source = Path(__file__).resolve().parents[2] / "world/tests/fixtures/counter.wat"
    world = World.create(source.read_bytes())
    assert world.exec("step", 3) == 4
    with pytest.raises(TypeError):
        world.exec("step", "3")
    with pytest.raises(ValueError):
        World.sandbox([])
    with pytest.raises(ValueError):
        World.sandbox([b"x"], timeout_ms=0)
    with pytest.raises(RuntimeError):
        World.sandbox([b"not a WebC archive"])
    for name in ("../bad@1.0.0", "a/b/c@1.0.0", "name", "a/b@latest"):
        with pytest.raises(ValueError):
            World.sandbox([b"invalid"], dependencies={name: b"x"})


def test_guest_command_arguments_output_exit_and_close(monkeypatch):
    monkeypatch.setenv("WORLD_TEST_HOST_ONLY", "must-stay-on-host")
    deps = {"wasmer/coreutils@1.0.25": UTILS.read_bytes()}
    with World.sandbox([BASH.read_bytes()], dependencies=deps, output_bytes=16) as guest:
        data = guest.exec("bash", "-c", 'printf "%s" "$1"', "arg0", "$HOME > file")
        assert data["stdout"] == b"$HOME > file"
        assert data["code"] == 0 and data["reason"] == "exited"
        data = guest.exec("bash", "-c", 'printf "%s" "$WORLD_TEST_HOST_ONLY"')
        assert data["stdout"] == b""
        data = guest.exec("bash", "-c", "printf 12345678901234567890; printf oops >&2; exit 7")
        assert data["stdout"] == b"1234567890123456" and data["stdout_truncated"]
        assert data["stderr"] == b"oops" and not data["stderr_truncated"]
        assert data["code"] == 7
        with pytest.raises(RuntimeError):
            guest.exec("not-a-packaged-command")
    guest.close()
    with pytest.raises(RuntimeError, match="closed"):
        guest.exec("bash", "-c", "true")


def test_python_code_and_private_workspace():
    with World.sandbox([PYTHON.read_bytes()], timeout_ms=120000) as guest:
        result = guest.exec_code("import sys; print(sys.version_info[:2], input())", stdin=b"guest\n")
        assert result["code"] == 0, result["stderr"]
        assert result["stdout"] == b"(3, 13) guest\n"
        assert guest.exec_code("open('/workspace/state', 'w').write('branch')")["code"] == 0
        assert guest.exec("python", "-c", "print(open('/workspace/state').read())")["stdout"] == b"branch\n"
        assert guest.exec_code("raise ValueError('deliberate')")["code"] != 0
        assert guest.exec_code("print(3 * 7)")["stdout"] == b"21\n"


def test_guest_timeout_and_clean_recovery():
    with World.sandbox([UTILS.read_bytes()]) as guest:
        # Warm the module before checking the command deadline.
        assert guest.exec("echo", "warm")["stdout"] == b"warm\n"
        with pytest.raises(ValueError):
            guest.exec("echo", "blocked", timeout_ms=60000)
        result = guest.exec("sleep", "5", timeout_ms=500)
        assert result["reason"] == "timeout" and result["code"] != 0
        assert guest.exec("cat", stdin=b"\x00\xfftest")["stdout"] == b"\x00\xfftest"


def test_manifest_must_grant_every_archive_before_opening():
    package = UTILS.read_bytes()
    identity = hashlib.sha256(package).hexdigest()
    with pytest.raises(ValueError):
        World.sandbox([package], manifest='{"network":"host"}')
    with pytest.raises(PermissionError):
        World.sandbox([package], manifest="{}")
    with pytest.raises(PermissionError):
        World.sandbox([package, b"unknown"], manifest=json.dumps({"package_sha256": [identity]}))
    with pytest.raises(PermissionError):
        World.sandbox([package], dependencies={"extra/name@1.0.0": b"unknown"},
                      manifest=json.dumps({"package_sha256": [identity]}))


def test_manifest_controls_command_and_input():
    package = UTILS.read_bytes()
    manifest = {"package_sha256": [hashlib.sha256(package).hexdigest()], "commands": ["echo", "pwd"]}
    with World.sandbox([package], manifest=json.dumps(manifest)) as guest:
        for command in ("cat", "/bin/echo", "echo.sh"):
            with pytest.raises(PermissionError):
                guest.exec(command)
        with pytest.raises(PermissionError):
            guest.exec("echo", stdin=b"")
        assert guest.exec("echo", "ok")["stdout"] == b"ok\n"
        assert guest.exec("pwd")["stdout"] == b"/\n"
    manifest.update(commands=["cat", "pwd"], stdin=True, workspace=True)
    with World.sandbox([package], manifest=json.dumps(manifest)) as guest:
        assert guest.exec("cat", stdin=b"hello")["stdout"] == b"hello"
        assert guest.exec("pwd")["stdout"] == b"/workspace\n"


@pytest.mark.parametrize("network, expected", [("disabled", b"denied\n"), ("loopback", b"bound\n")])
def test_manifest_internal_sockets(network, expected):
    package = PYTHON.read_bytes()
    manifest = {"package_sha256": [hashlib.sha256(package).hexdigest()],
                "commands": ["python"], "network": network}
    probe = """import socket
try:
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        s.listen()
        print('bound')
except OSError:
    print('denied')
"""
    with World.sandbox([package], manifest=json.dumps(manifest), timeout_ms=120000) as guest:
        result = guest.exec_code(probe)
        assert result["code"] == 0, result["stderr"]
        assert result["stdout"] == expected


def test_world_config_applies_permissions_deadline_and_output():
    from wasmer_rl import WorldConfig

    package = UTILS.read_bytes()
    manifest = json.dumps({"package_sha256": [hashlib.sha256(package).hexdigest()],
                           "commands": ["echo", "sleep"]})
    cfg = WorldConfig(timeout_ms=30000, output_bytes=3, manifest=manifest)
    with cfg.sandbox([package]) as guest:
        with pytest.raises(PermissionError):
            guest.exec("cat")
        with pytest.raises(ValueError):
            guest.exec("echo", "too long", timeout_ms=30001)
        result = guest.exec("echo", "hello")
        assert result["stdout"] == b"hel" and result["stdout_truncated"]
        assert guest.exec("sleep", "5", timeout_ms=200)["reason"] == "timeout"
