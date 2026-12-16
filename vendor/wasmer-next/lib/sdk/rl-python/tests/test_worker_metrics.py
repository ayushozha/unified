"""Exercise the optional private scrape endpoint without exposing job details."""

from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from threading import Event

import pytest

pytest.importorskip("psutil")
pytest.importorskip("starlette")
pytest.importorskip("uvicorn")
fusion = pytest.importorskip("sandbox_fusion")
parser = pytest.importorskip("prometheus_client.parser")
requests = import_module("requests")
server = import_module("wasmer_rl.fusion_server")
listener = import_module("fusion_listener").listener
client = import_module("test_fusion_server")


def scrape(url):
    response = requests.get(url + "/metrics", timeout=5)
    assert response.status_code == 200
    assert response.headers["Cache-Control"] == "no-store"
    assert "private-marker" not in response.text
    return {
        (sample.name, tuple(sorted(sample.labels.items()))): sample.value
        for family in parser.text_string_to_metric_families(response.text)
        for sample in family.samples
    }


def test_off_and_isolated():
    with pytest.raises(TypeError):
        server.create_app(None, metrics="false")
    with listener(server.create_app(None)) as url:
        assert requests.get(url + "/metrics", timeout=5).status_code == 404
    with listener(server.create_app(None, metrics=True)) as url:
        assert (
            requests.get(
                url + "/metrics", headers={"Origin": "https://invalid.example"}, timeout=5
            ).status_code
            == 403
        )
        assert (
            requests.get(url + "/metrics", headers={"Host": "invalid.example"}, timeout=5).status_code == 400
        )
        assert requests.post(url + "/run_code", json={"code": False}, timeout=5).status_code == 422
        values = scrape(url)
        assert values["wasmer_rl_requests_total", (("status", "422"),)] == 1
    with listener(server.create_app(None, metrics=True)) as url:
        values = scrape(url)
        assert values["wasmer_rl_request_duration_seconds_count", ()] == 0
        assert not any(name == "wasmer_rl_requests_total" for name, _ in values)


def test_busy_and_recovered():
    started, release = Event(), Event()

    class Runner:
        def run(self, request):
            started.set()
            if not release.wait(15):
                raise RuntimeError("test did not release worker")
            return fusion.RunCodeResponse(status="SandboxError", message="private-marker")

    with listener(server.create_app(Runner(), metrics=True)) as url, ThreadPoolExecutor(1) as pool:
        result = pool.submit(
            requests.post, url + "/run_code", json={"language": "python", "code": "pass"}, timeout=15
        )
        try:
            assert started.wait(5)
            assert scrape(url)["wasmer_rl_active_jobs", ()] == 1
            assert (
                requests.post(
                    url + "/run_code", json={"code": "pass", "language": "python"}, timeout=5
                ).status_code
                == 503
            )
        finally:
            release.set()
        assert result.result(timeout=5).json()["status"] == "SandboxError"
        values = scrape(url)
        assert values["wasmer_rl_active_jobs", ()] == 0
        assert values["wasmer_rl_requests_total", (("status", "503"),)] == 1
        assert values["wasmer_rl_jobs_total", (("outcome", "sandbox_error"),)] == 1


def test_real_statuses_and_counters():
    package = (client.ROOT / "examples/python--python@3.13.5.webc").read_bytes()
    runner = server.PythonRunner(package, client.DIGEST)
    with listener(server.create_app(runner, metrics=True, concurrency=2)) as url:
        before = scrape(url)
        assert client.run(url, "print('private-marker')").status == "Success"
        assert client.run(url, "raise ValueError('private-marker')").status == "Failed"
        assert client.run(url, "while True: pass", run_timeout=0.2).run_result.status == "TimeLimitExceeded"
        values = scrape(url)
    assert values["wasmer_rl_worker_capacity", ()] == 2
    assert values["wasmer_rl_active_jobs", ()] == 0
    assert values["wasmer_rl_cpu_seconds_total", ()] > before["wasmer_rl_cpu_seconds_total", ()] > 0
    assert values["wasmer_rl_resident_memory_bytes", ()] > 0
    assert values["wasmer_rl_request_duration_seconds_count", ()] == 3
    assert values["wasmer_rl_request_duration_seconds_sum", ()] > 0
    assert values["wasmer_rl_requests_total", (("status", "200"),)] == 3
    for outcome in ("success", "failed", "timeout"):
        assert values["wasmer_rl_jobs_total", (("outcome", outcome),)] == 1


def test_runner_exception_releases_capacity():
    class Invalid:
        def run(self, request):
            raise ValueError("private-marker")

    with listener(server.create_app(Invalid(), metrics=True)) as url:
        for _ in range(2):
            response = requests.post(
                url + "/run_code", json={"language": "python", "code": "pass"}, timeout=5
            )
            assert response.status_code == 422
        values = scrape(url)
        assert values["wasmer_rl_active_jobs", ()] == 0
        assert values["wasmer_rl_jobs_total", (("outcome", "error"),)] == 2
        assert values["wasmer_rl_requests_total", (("status", "422"),)] == 2
        assert ("wasmer_rl_request_duration_seconds_bucket", (("le", "0.001"),)) in values
