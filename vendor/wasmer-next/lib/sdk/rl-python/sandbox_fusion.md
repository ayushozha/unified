# Run SandboxFusion Python requests on Unified

Install a release wheel of the [Python SDK](README.md) with its `fusion`
extra and set `WASMER_TEST_FILES` to the pinned fixture tree. Run examples
from this directory. Only package installation needs network access.

```sh
python -m pip install 'wasmer-rl[fusion]' --no-index --find-links /path/to/wheelhouse
python -m pytest -p no:cacheprovider tests/test_fusion.py
```

Use the [upstream Python request and response types](https://bytedance.github.io/SandboxFusion/docs/docs/how-to/python-sdk/).
The operator supplies the trusted image and digest. Each call creates a
new private workspace, boots a guest interpreter, and closes the sandbox.

```python
import os
from pathlib import Path
from sandbox_fusion import RunCodeRequest
from wasmer_rl.sandbox_fusion import PythonRunner

package = Path(os.environ["WASMER_TEST_FILES"]) / "examples/python--python@3.13.5.webc"
runner = PythonRunner(package.read_bytes(), "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab")
result = runner.run(RunCodeRequest(language="python", code="print(int(input()) + 1)", stdin="41"))
assert result.status == "Success" and result.run_result.stdout == "42\n"
```

## Limits and results

- This adapter supports Python. It rejects other languages. No compiler
  runs, and `compile_result` is null. Nonzero exit codes are reported as
  failed jobs with a completed command. Check both status fields.
- The guest receives no host environment, host directories or network.
  `run_timeout` accepts a positive duration up to 60 seconds, rounded up
  to milliseconds. This command deadline excludes the time to open the
  sandbox, transfer files, and close the sandbox. Allow extra time on the client.
- Source is limited to 64 KiB, stdin to 1 MiB, and each output stream to
  1 MiB. Truncated output fails the job. Invalid UTF-8 in a stream is
  replaced on conversion to text. Use files to return exact bytes.
- Use canonical, relative paths in `files` and `fetch_files`. Encode each
  upload in base64. Combined path count is at most 32. Each transfer
  direction allows 512 KiB of file contents in total. Fetch runs for a
  successful exit. A transfer failure gives a generic sandbox error.
- Command limits do not cap memory use of the entire process tree. Use
  the adapter locally with controlled workloads.

## Start the local HTTP service

Use this checkout's release wheel with the `fusion` extra. The server binds
to 127.0.0.1 and accepts one active job by default. To run concurrent jobs,
set `--concurrency` to the number of independent sandboxes the host can support.
Start with a local port that is free.

```sh
python -m wasmer_rl.fusion_server "$WASMER_TEST_FILES/examples/python--python@3.13.5.webc" \
  --sha256 c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab --port 8080
```

Call [POST /run_code](https://bytedance.github.io/SandboxFusion/docs/api/run-code-run-code-post/)
from a second shell. The official client accepts the URL in the request or in
`SANDBOX_FUSION_ENDPOINT`. Its asynchronous counterpart is `run_code_async`.
The example disables retries to avoid inadvertently repeating a job.

```python
import os
from sandbox_fusion import RunCodeRequest, run_code

endpoint = os.environ.get("SANDBOX_FUSION_ENDPOINT", "http://127.0.0.1:8080")
reply = run_code(
    RunCodeRequest(language="python", code="print(int(input()) ** 2)", stdin="9"),
    endpoint=endpoint, max_attempts=1, client_timeout=90,
)
assert reply.status == "Success" and reply.run_result.stdout == "81\n"
```

Stop the service with Ctrl+C. It accepts JSON requests up to 3 MiB, limits
body upload to 10 seconds and rejects browser origins. A busy worker pool
returns 503. Invalid requests return 422 without echoing caller content.
Use this service only for controlled local jobs. It has no authentication,
remote transport security or global memory controller. Other languages,
notebooks, dataset evaluation and absolute file paths are outside this
Python integration.

### Monitor the local worker

Install the `fusion` and `metrics` extras for this SDK. Add `--metrics` to the
server command above, then use the same port to check the worker.

```sh
curl --fail --silent http://127.0.0.1:8080/metrics
```

The [Prometheus client](https://prometheus.github.io/client_python/) uses a
separate registry for each application. [psutil](https://psutil.readthedocs.io/en/latest/)
provides CPU and memory for the whole service process. Collection defaults
to off. No extra listener opens. A scrape never includes code, paths, request
contents or exception text. The endpoint has the same loopback restrictions
as the runner. It is intended for a trusted local operator.

| Metric | Meaning |
| --- | --- |
| `wasmer_rl_worker_capacity`, `wasmer_rl_active_jobs` | Configured worker slots and occupied runner slots. |
| `wasmer_rl_requests_total` | Calls handled at the run route, grouped by HTTP status or `aborted`. Includes 503 rejections. |
| `wasmer_rl_jobs_total` | Calls that entered the runner, grouped by success, failed program, timeout, sandbox failure or runner error. |
| `wasmer_rl_request_duration_seconds` | Time from entering the route until a response is built. Includes upload and queue time. Excludes sending the response. |
| `wasmer_rl_cpu_seconds_total` | Cumulative process user and system CPU time. |
| `wasmer_rl_resident_memory_bytes` | Process RSS at scrape time. It may fall when the OS compresses pages. |

A program that raises an exception still produces an HTTP 200 job result.
Use job outcomes to count guest failures. Use HTTP 503 to measure rejected
work. Estimate p99 over a sample window with the following PromQL query.

```promql
histogram_quantile(0.99, sum by (le) (rate(wasmer_rl_request_duration_seconds_bucket[5m])))
```

### Handle bursts

The server reserves a slot before reading the body. The default returns
503 immediately if all slots are busy. Set `--max-queue` to allow a
bounded number of waiting clients. They wait at most ten seconds for a
slot, then have the usual ten seconds to upload. A cancelled client frees
its place in the queue. An already running job keeps its slot until the
runner returns.

Install the metrics extra to use either optional memory check. Neither
requires exposing the scrape route. Use integer bytes for both options.

- `--max-rss-bytes` rejects a job when the process resident size reaches
  the selected limit.
- `--min-available-bytes` rejects a job when the operating system reports
  less available memory than the selected reserve.

The same settings are available as `max_queue`, `max_rss_bytes` and
`min_available_bytes` in `create_app`. Set thresholds for the specific host
and workload. A failed sample returns 503. Checks run before upload and
again before dispatch. They do not stop a running job, reserve memory for
concurrent allocations or control server transport buffers. Leave headroom
for those costs. On a compressing host, RSS can decrease during pressure.

With monitoring enabled, `wasmer_rl_waiting_jobs` counts queued callers.
`wasmer_rl_rejections_total` separates a full queue (`full`), an expired
wait (`expired`), process size (`rss`), host reserve (`available`) and
a failed memory reading (`sample_error`). These labels never contain
client data.

### Prioritize short requests

An embedding application can set `scope["state"]["wasmer_realtime"] = True`
in trusted ASGI middleware for a latency-sensitive request. Use a separate
state dictionary per request. Classify on the server using authenticated
information. Never copy a client-supplied flag. The standalone worker
does not give special treatment to headers, URLs or request fields.

Set `max_queue` above zero for waiting requests. Each lane runs in arrival
order. While both lanes have work, the server grants up to three priority
slots and then one ordinary slot. A full queue still returns 503. Both
lanes share the same concurrency limit, wait timeout and memory checks.
No running job is interrupted. A long job can still delay both lanes.
Plain requests all use the ordinary lane.
