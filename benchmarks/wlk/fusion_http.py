"""Include the synchronous official client and a real loopback HTTP server in the candidate."""

import sys

from fusion_trials import COUNT, checked, load, trial
from measure import ROOT, save
from sandbox_fusion import run_code

sys.path.insert(0, str(ROOT / "vendor/wasmer-next/lib/sdk/rl-python/tests"))
from fusion_listener import listener
from wasmer_rl.fusion_server import create_app

if __name__ == "__main__":
    _, runner = load()
    before = trial(lambda request: checked(runner.run(request)))
    with listener(create_app(runner)) as url:
        after = trial(
            lambda request: checked(run_code(request, endpoint=url, max_attempts=1, client_timeout=150))
        )
    save(
        "INT-01",
        __file__,
        before,
        after,
        [
            {
                "name": "Typed runner and HTTP client parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Matched {COUNT} complete verification responses per route with a separate arithmetic reference.",
            }
        ],
        "Install the release Python SDK with the fusion extra and set WASMER_TEST_FILES. Follow the Python "
        "example in sandbox_fusion.md. Compare the typed runner with the official synchronous client "
        "against an ephemeral Uvicorn listener on 127.0.0.1. Each request includes starting and closing "
        "a fresh WASIX Python sandbox. Only the HTTP series includes network and JSON overhead. "
        "The server and client share a process. Sample memory before and after each series. Peak usage "
        "and compression are unmeasured. The four warm requests are a smoke check, not a tail estimate.",
    )
