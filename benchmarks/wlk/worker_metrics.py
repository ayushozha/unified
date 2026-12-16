"""Measure HTTP execution with and without local process and job metrics."""

import sys

import requests
from fusion_trials import COUNT, checked, load, trial
from measure import ROOT, save
from prometheus_client.parser import text_string_to_metric_families
from sandbox_fusion import run_code

sys.path.insert(0, str(ROOT / "vendor/wasmer-next/lib/sdk/rl-python/tests"))
from fusion_listener import listener
from wasmer_rl.fusion_server import create_app


def measure(enabled):
    _, runner = load()
    with listener(create_app(runner, metrics=enabled)) as url:
        result = trial(
            lambda request: checked(run_code(request, endpoint=url, max_attempts=1, client_timeout=150))
        )
        report = requests.get(url + "/metrics", timeout=5)
        if not enabled:
            if report.status_code != 404:
                raise ValueError("metrics should be off")
        else:
            report.raise_for_status()
            samples = {
                s.name: s.value
                for group in text_string_to_metric_families(report.text)
                for s in group.samples
            }
            if any(
                samples[name] != COUNT
                for name in (
                    "wasmer_rl_jobs_total",
                    "wasmer_rl_requests_total",
                    "wasmer_rl_request_duration_seconds_count",
                )
            ):
                raise ValueError("missing completions")
            if (
                samples["wasmer_rl_active_jobs"]
                or min(samples["wasmer_rl_cpu_seconds_total"], samples["wasmer_rl_resident_memory_bytes"])
                <= 0
            ):
                raise ValueError("invalid process or occupancy metrics")
    return result


if __name__ == "__main__":
    before = measure(False)
    after = measure(True)
    save(
        "INF-09b",
        __file__,
        before,
        after,
        [
            {
                "name": "Verified jobs and a private registry",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"The official client verified {COUNT} actual WASIX jobs on each path and the scrape accounted for every captured job.",
            }
        ],
        "Install the local release SDK with fusion and metrics extras. Set WASMER_TEST_FILES to the private fixtures. Run two sequential loopback workers with the same typed client and checks, enabling the scrape route on the second. Each job includes fresh WASIX guest startup. Check metrics after timing. Client and server share a process. Report initial and final physical footprint and RSS. Compression and peak usage are not measured. Only four warm calls per path, so these figures are a smoke check.",
        capability="INF-09",
    )
