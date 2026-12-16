"""Compare the raw WASIX sandbox with the optional SandboxFusion Python adapter."""

import json

from fusion_trials import COUNT, DIGEST, checked, load, trial
from measure import save
from wasmer_rl import WorldConfig

if __name__ == "__main__":
    package, runner = load()
    config = WorldConfig(
        timeout_ms=60_000,
        output_bytes=1 << 20,
        manifest=json.dumps(
            {"package_sha256": [DIGEST], "commands": ["python"], "workspace": True, "stdin": True}
        ),
    )

    def direct(request):
        with config.sandbox([package]) as guest:
            result = guest.exec(
                "python", "-B", "-c", request.code, stdin=request.stdin.encode(), timeout_ms=45_000
            )
            if result["reason"] != "exited" or result["stdout_truncated"] or result["stderr_truncated"]:
                raise ValueError("incomplete reference")
            return result["code"], result["stdout"].decode(), result["stderr"].decode()

    before = trial(direct)
    after = trial(lambda req: checked(runner.run(req)))
    save(
        "INT-01a",
        __file__,
        before,
        after,
        [
            {
                "name": "Official response and arithmetic parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified every status, return code, stdout and stderr for {COUNT} jobs per path.",
            }
        ],
        "Install the release Python SDK with the fusion extra and set WASMER_TEST_FILES. Run identical "
        "Python source and distinct stdin on both paths. Each job creates its own WASIX sandbox and "
        "closes it before the timer stops. Warm denotes later jobs in the same host process. "
        "P95 and P99 are the maximum of four warm requests. This smoke test is not a tail estimate. "
        "The process memory samples include caches. Peak and compression data are unmeasured. "
        "This first comparison excludes HTTP transport.",
        capability="INT-01",
    )
