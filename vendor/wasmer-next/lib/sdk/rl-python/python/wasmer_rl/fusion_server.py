"""A loopback-only SandboxFusion /run_code service for controlled Python workloads."""

import argparse
import asyncio
import json
from pathlib import Path

import uvicorn
from sandbox_fusion import RunCodeRequest
from starlette.applications import Starlette
from starlette.middleware import Middleware
from starlette.middleware.trustedhost import TrustedHostMiddleware
from starlette.requests import Request
from starlette.responses import JSONResponse
from starlette.routing import Route

from ._admission import Admission
from .sandbox_fusion import MAX_OUTPUT, PythonRunner

HOST = "127.0.0.1"
MAX_BODY = 3 * MAX_OUTPUT
UPLOAD_SECONDS = 10


class _Payload(RunCodeRequest):
    class Config:
        extra = "forbid"
        allow_inf_nan = False


def create_app(
    runner: PythonRunner,
    *,
    concurrency: int = 1,
    metrics: bool = False,
    max_queue: int = 0,
    max_rss_bytes: int | None = None,
    min_available_bytes: int | None = None,
) -> Starlette:
    if type(concurrency) is not int or concurrency < 1:
        raise ValueError("concurrency must be a positive integer")
    if type(metrics) is not bool:
        raise TypeError("metrics must be a boolean")
    monitor = None
    if metrics:
        from ._metrics import WorkerMetrics

        monitor = WorkerMetrics(concurrency)

    admission = Admission(concurrency, max_queue, max_rss_bytes, min_available_bytes, monitor)

    def execute(body):
        try:
            data = json.loads(body)
            if not isinstance(data, dict) or not isinstance(data.get("code"), str):
                raise TypeError("expected Python source")
            if data.get("stdin") is not None and not isinstance(data["stdin"], str):
                raise TypeError("invalid stdin")
            if any(type(data.get(key, 0)) not in (float, int) for key in ("compile_timeout", "run_timeout")):
                raise TypeError("invalid timeout")
            files = data.get("files", {})
            fetch = data.get("fetch_files", [])
            if not isinstance(files, dict) or not all(isinstance(v, str) for v in files.values()):
                raise TypeError("invalid uploads")
            if not isinstance(fetch, list) or not all(isinstance(path, str) for path in fetch):
                raise TypeError("invalid downloads")
            request = _Payload(**data)
            response = monitor.run(runner.run, request) if monitor else runner.run(request)
        except (ValueError, TypeError, OverflowError, RecursionError):
            return JSONResponse({"detail": "invalid Python run request"}, status_code=422)
        return JSONResponse(response.dict())

    async def receive_body(request: Request):
        body = bytearray()
        try:
            async with asyncio.timeout(UPLOAD_SECONDS):
                async for chunk in request.stream():
                    if len(chunk) > MAX_BODY - len(body):
                        return JSONResponse({"detail": "request too large"}, status_code=413)
                    body.extend(chunk)
        except TimeoutError:
            return JSONResponse({"detail": "request timed out"}, status_code=408)
        return body

    async def run_code(request: Request):
        if "origin" in request.headers:
            return JSONResponse({"detail": "browser requests disabled"}, status_code=403)
        media_type = request.headers.get("content-type", "").partition(";")[0].strip().lower()
        if media_type != "application/json":
            return JSONResponse({"detail": "expected JSON"}, status_code=415)
        return await admission.dispatch(request, receive_body, execute)

    handle = monitor.observe(run_code) if monitor else run_code
    routes = [Route("/run_code", handle, methods=["POST"])]
    if monitor:
        routes.append(Route("/metrics", monitor.scrape, methods=["GET"]))
    return Starlette(
        routes=routes,
        middleware=[Middleware(TrustedHostMiddleware, allowed_hosts=[HOST, "localhost"])],
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="local Python WebC")
    parser.add_argument("--sha256", required=True, help="trusted image digest")
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--concurrency", type=int, default=1)
    parser.add_argument(
        "--metrics", action="store_true", help="expose Prometheus metrics on this loopback listener"
    )
    parser.add_argument("--max-queue", type=int, default=0, help="maximum callers waiting for a slot")
    parser.add_argument("--max-rss-bytes", type=int, help="reject when process RSS reaches this value")
    parser.add_argument("--min-available-bytes", type=int, help="reserve this much available system memory")
    args = parser.parse_args()
    runner = PythonRunner(args.package.read_bytes(), args.sha256)
    app = create_app(
        runner,
        concurrency=args.concurrency,
        metrics=args.metrics,
        max_queue=args.max_queue,
        max_rss_bytes=args.max_rss_bytes,
        min_available_bytes=args.min_available_bytes,
    )
    uvicorn.run(app, host=HOST, port=args.port, proxy_headers=False, ws="none", access_log=False)


if __name__ == "__main__":
    main()
