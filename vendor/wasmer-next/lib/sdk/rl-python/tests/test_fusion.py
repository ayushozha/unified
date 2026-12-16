"""Use the official client models and real offline WASIX Python processes."""

import base64
import os
from importlib import import_module
from pathlib import Path

import pytest

fusion = pytest.importorskip("sandbox_fusion")
runner_module = import_module("wasmer_rl.sandbox_fusion")
ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
DIGEST = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"


@pytest.fixture(scope="module")
def runner():
    package = (ROOT / "examples/python--python@3.13.5.webc").read_bytes()
    return runner_module.PythonRunner(package, DIGEST)


def request(**kwargs):
    args = {"language": "python", "code": "pass", "run_timeout": 45}
    return fusion.RunCodeRequest(**{**args, **kwargs})


def test_reject_unpinned():
    with pytest.raises(ValueError, match="digest"):
        runner_module.PythonRunner(b"other", DIGEST)


@pytest.mark.parametrize(
    "args",
    [
        {"language": "bash"},
        {"run_timeout": 0},
        {"run_timeout": float("nan")},
        {"run_timeout": float("inf")},
        {"run_timeout": runner_module.MAX_TIMEOUT + 1},
        {"compile_timeout": -1},
        {"code": "print(1)\0"},
        {"code": "λ" * (runner_module.MAX_SOURCE // 2 + 1)},
        {"stdin": "a" * (runner_module.MAX_OUTPUT + 1)},
        {"files": {"bad": "!?"}},
        {"files": {"bad": None}},
        {"files": {"dir": "", "dir/a": ""}},
        {"fetch_files": ["a", "a"]},
        {"files": {"a": base64.b64encode(b"a" * (runner_module.MAX_FILE_BYTES + 1)).decode()}},
    ],
)
def test_reject_invalid_requests(runner, args):
    with pytest.raises(ValueError):
        runner.run(request(**args))


@pytest.mark.parametrize("name", ["", ".", "/absolute", "sub/../file", "a//b", "a\\b", "a\0", "λ" * 128])
def test_reject_unsafe_path(runner, name):
    with pytest.raises(ValueError):
        runner.run(request(fetch_files=[name]))


def test_binary_files_input_and_output(runner, monkeypatch):
    monkeypatch.setenv("FUSION_HOST_ONLY", "must not cross")
    program = """
import os, sys
from importlib import import_module
from pathlib import Path
assert "FUSION_HOST_ONLY" not in os.environ
raw = Path("in/data").read_bytes()
Path("result").write_bytes(raw[::-1])
print(input().upper())
print("note", file=sys.stderr)
"""
    payload = bytes(range(256))
    response = runner.run(
        request(
            code=program,
            stdin="hello λ\n",
            files={"in/data": base64.b64encode(payload).decode()},
            fetch_files=["result"],
        )
    )
    assert isinstance(response, fusion.RunCodeResponse)
    assert response.status == "Success" and response.compile_result is None
    output = response.run_result
    assert output.status == "Finished" and output.return_code == 0 and output.execution_time > 0
    assert output.stdout == "HELLO Λ\n" and output.stderr == "note\n"
    assert base64.b64decode(response.files["result"]) == payload[::-1]
    fresh = runner.run(request(code="import os; print(os.path.exists('result'))"))
    assert fresh.status == "Success" and fresh.run_result.stdout == "False\n"


def test_guest_error_is_not_a_service_failure(runner):
    response = runner.run(request(code="import sys; print('no',file=sys.stderr);sys.exit(9)"))
    assert response.status == "Failed" and response.run_result.status == "Finished"
    assert response.run_result.return_code == 9 and response.run_result.stderr == "no\n"


def test_deadline_and_recovery(runner):
    # Upload first so the Python package is compiled before starting the command deadline.
    expired = runner.run(request(code="while True: pass", files={"marker": ""}, run_timeout=0.2))
    assert expired.status == "Failed" and expired.run_result.status == "TimeLimitExceeded"
    result = runner.run(request(code="import os; assert not os.path.exists('marker'); print(42)"))
    assert result.status == "Success" and result.run_result.stdout == "42\n"


def test_output_limit(runner):
    result = runner.run(request(code=f"print('a'*{runner_module.MAX_OUTPUT + 1})"))
    assert result.status == "Failed" and result.run_result.status == "Error"
    assert len(result.run_result.stdout.encode()) == runner_module.MAX_OUTPUT


def test_bad_fetch_does_not_expose_internal_logs(runner):
    result = runner.run(request(fetch_files=["missing"]))
    assert result.status == "SandboxError"
    assert "Traceback" not in result.message and not result.files
