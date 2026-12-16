"""Exercise the unmodified SandboxFusion clients against an actual loopback listener."""

import asyncio
import base64
import os
import socket
from importlib import import_module
from pathlib import Path
from urllib.parse import urlsplit

import pytest

fusion = pytest.importorskip("sandbox_fusion")
pytest.importorskip("uvicorn")
pytest.importorskip("starlette")
requests = import_module("requests")
server = import_module("wasmer_rl.fusion_server")
listener = import_module("fusion_listener").listener
ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
DIGEST = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"


@pytest.fixture(scope="module")
def endpoint():
    package = (ROOT / "examples/python--python@3.13.5.webc").read_bytes()
    runner = server.PythonRunner(package, DIGEST)
    with listener(server.create_app(runner)) as url:
        yield url
    with socket.socket() as connection:
        assert connection.connect_ex((server.HOST, urlsplit(url).port)) != 0


def run(url, code, **fields):
    fields.setdefault("run_timeout", 45)
    request = fusion.RunCodeRequest(code=code, language="python", **fields)
    return fusion.run_code(request, endpoint=url, max_attempts=1, client_timeout=150)


def test_sync_files(endpoint):
    actual = run(
        endpoint,
        "print(input().upper());open('b','wb').write(open('a','rb').read()[::-1])",
        stdin="hello\n",
        files={"a": "AP8="},
        fetch_files=["b"],
    )
    assert actual.status == "Success" and actual.run_result.return_code == 0
    assert actual.run_result.stdout == "HELLO\n"
    assert base64.b64decode(actual.files["b"]) == b"\xff\0"


def test_async_exception(endpoint):
    req = fusion.RunCodeRequest(code="raise ValueError('expected')", language="python", run_timeout=45)
    failed = asyncio.run(fusion.run_code_async(req, endpoint=endpoint, max_attempts=1, client_timeout=150))
    assert failed.status == "Failed" and failed.run_result.return_code != 0
    assert "ValueError: expected" in failed.run_result.stderr


def test_timeout_then_clean_workspace(endpoint):
    fail = run(endpoint, "while True: pass", files={"marker": ""}, run_timeout=0.2)
    assert fail.status == "Failed" and fail.run_result.status == "TimeLimitExceeded"
    ok = run(endpoint, "import os;print(os.path.exists('marker'))")
    assert ok.status == "Success" and ok.run_result.stdout == "False\n"


@pytest.mark.parametrize(
    "body,expected",
    [
        ({"language": "python", "code": "pass", "runtime": "client-override"}, 422),
        ({"language": "other", "code": "pass"}, 422),
        ({"language": "python", "code": "pass", "files": {"../out": "Zg=="}}, 422),
        ({"language": "python", "code": False}, 422),
        ({"language": "python", "code": "pass", "run_timeout": False}, 422),
        ({"language": "python", "code": "pass", "fetch_files": ["/tmp/a"]}, 422),
        ({"language": "python", "code": "pass", "files": {"test": 1234}}, 422),
        ({"language": "python", "code": "pass", "stdin": 1}, 422),
        ({"language": "python", "code": "pass", "fetch_files": [1]}, 422),
        ([], 422),
    ],
)
def test_bad_request(endpoint, body, expected):
    response = requests.post(endpoint + "/run_code", json=body, timeout=5)
    assert response.status_code == expected
    assert "client-override" not in response.text


def test_protocol_limits(endpoint):
    url = endpoint + "/run_code"
    assert requests.get(url, timeout=5).status_code == 405
    assert requests.post(url, data="text", timeout=5).status_code == 415
    assert (
        requests.post(url, json={}, headers={"Origin": "https://invalid.example"}, timeout=5).status_code
        == 403
    )
    assert requests.post(url, json={}, headers={"Host": "invalid.example"}, timeout=5).status_code == 400
    headers = {"Content-Type": "application/json"}
    assert requests.post(url, data="{", headers=headers, timeout=5).status_code == 422
    chunks = (b"x" * size for size in [server.MAX_BODY, 1])
    assert requests.post(url, data=chunks, headers=headers, timeout=8).status_code == 413


def test_capacity_and_recovery():
    from concurrent.futures import ThreadPoolExecutor
    from threading import Event

    entered = Event()
    release = Event()

    class Blocker:
        def run(self, request):
            entered.set()
            if not release.wait(10):
                raise RuntimeError("test did not release worker")
            return fusion.RunCodeResponse(status="Failed", message="controlled result")

    with pytest.raises(ValueError):
        server.create_app(Blocker(), concurrency=0)
    with listener(server.create_app(Blocker())) as url, ThreadPoolExecutor(1) as executor:
        first = executor.submit(run, url, "pass")
        try:
            assert entered.wait(5)
            busy = requests.post(url + "/run_code", json={"language": "python", "code": "pass"}, timeout=5)
            assert busy.status_code == 503
        finally:
            release.set()
        assert first.result(timeout=5).status == "Failed"
        assert run(url, "pass").status == "Failed"
