"""Low-cardinality metrics for one local SandboxFusion application."""

from time import perf_counter

import psutil
from prometheus_client import (
    CONTENT_TYPE_LATEST,
    CollectorRegistry,
    Counter,
    Gauge,
    Histogram,
    generate_latest,
)
from prometheus_client.core import CounterMetricFamily, GaugeMetricFamily
from starlette.responses import Response


class _Process:
    def collect(self):
        process = psutil.Process()
        with process.oneshot():
            cpu = process.cpu_times()
            yield CounterMetricFamily(
                "wasmer_rl_cpu_seconds",
                "Service process user and system CPU time.",
                value=cpu.user + cpu.system,
            )
            yield GaugeMetricFamily(
                "wasmer_rl_resident_memory_bytes",
                "Resident bytes of the service process.",
                value=process.memory_info().rss,
            )


class WorkerMetrics:
    def __init__(self, capacity):
        registry = self.registry = CollectorRegistry()
        registry.register(_Process())
        Gauge("wasmer_rl_worker_capacity", "Maximum concurrent jobs.", registry=registry).set(capacity)
        self.active = Gauge("wasmer_rl_active_jobs", "Jobs currently inside the runner.", registry=registry)
        self.waiting = Gauge("wasmer_rl_waiting_jobs", "Requests waiting for admission.", registry=registry)
        self.rejections = Counter(
            "wasmer_rl_rejections", "Requests declined by the worker.", ["reason"], registry=registry
        )
        self.jobs = Counter("wasmer_rl_jobs", "Runner completions.", ["outcome"], registry=registry)
        self.requests = Counter(
            "wasmer_rl_requests", "Run requests by response status.", ["status"], registry=registry
        )
        self.elapsed = Histogram(
            "wasmer_rl_request_duration_seconds",
            "Time from request handling to response creation.",
            buckets=(0.00002, 0.00004, 0.0001, 0.00025, 0.0005, 0.001, 0.002, *Histogram.DEFAULT_BUCKETS),
            registry=registry,
        )

    def run(self, call, job):
        outcome = "error"
        with self.active.track_inprogress():
            try:
                response = call(job)
                if response.status == "Success":
                    outcome = "success"
                elif response.status == "Failed":
                    result = response.run_result
                    outcome = "timeout" if result and result.status == "TimeLimitExceeded" else "failed"
                elif response.status == "SandboxError":
                    outcome = "sandbox_error"
                return response
            finally:
                self.jobs.labels(outcome).inc()

    def observe(self, dispatch):
        async def route(request):
            status = "aborted"
            start = perf_counter()
            try:
                response = await dispatch(request)
                status = str(response.status_code)
                return response
            finally:
                self.elapsed.observe(perf_counter() - start)
                self.requests.labels(status).inc()

        return route

    async def scrape(self, request):
        if "origin" in request.headers:
            return Response(status_code=403)
        return Response(
            generate_latest(self.registry),
            headers={"Content-Type": CONTENT_TYPE_LATEST, "Cache-Control": "no-store"},
        )
