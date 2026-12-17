"""Guest entrypoint. Read one UTF-8 pytest module on stdin and emit a JSON report."""

import json
import os
import sys
import tempfile
from pathlib import Path

import pytest
from hypothesis import settings

MAX_BYTES = 256 * 1024
MAX_DETAILS = 4
MAX_MESSAGE = 2048


class Results:
    def __init__(self):
        self.collected = 0
        self.counts = {"passed": 0, "failed": 0, "skipped": 0, "errors": 0}
        self.details = []

    def pytest_collection_finish(self, session):
        self.collected = len(session.items)

    def problem(self, report):
        if len(self.details) < MAX_DETAILS:
            self.details.append(report.longreprtext[-MAX_MESSAGE:])

    def pytest_internalerror(self, excrepr):
        self.counts["errors"] += 1
        if len(self.details) < MAX_DETAILS:
            self.details.append(str(excrepr)[-MAX_MESSAGE:])

    def pytest_collectreport(self, report):
        if report.skipped:
            self.counts["skipped"] += 1
        elif report.failed:
            self.counts["errors"] += 1
            self.problem(report)

    def pytest_runtest_logreport(self, report):
        if report.failed:
            self.counts["failed" if report.when == "call" else "errors"] += 1
            self.problem(report)
        elif report.skipped or hasattr(report, "wasxfail"):
            self.counts["skipped"] += 1
        elif report.when == "call" and report.passed:
            self.counts["passed"] += 1

    def render(self, status):
        return {
            "exit": int(status),
            "collected": self.collected,
            **self.counts,
            "complete": status == 0
            and self.collected > 0
            and self.counts["passed"] == self.collected
            and not any(self.counts[key] for key in ("skipped", "failed", "errors")),
            "details": self.details,
        }


def run_suite(module, workspace="/workspace"):
    """Run one public suite in a new directory inside an isolated WASIX guest."""
    if len(module) > MAX_BYTES:
        raise ValueError("test module exceeds 256 KiB")
    os.environ["PYTEST_DISABLE_PLUGIN_AUTOLOAD"] = "1"
    settings.register_profile("wasix", database=None, derandomize=True, deadline=None)
    settings.load_profile("wasix")
    results = Results()
    with tempfile.TemporaryDirectory(dir=workspace) as work:
        path = Path(work) / "test_candidate.py"
        path.write_text(module.decode("utf-8"), encoding="utf-8")
        status = pytest.main(
            [
                "-p",
                "no:cacheprovider",
                # WASIX has no native signal descriptor for faulthandler.enable().
                "-p",
                "no:faulthandler",
                "-p",
                "no:terminal",
                "-p",
                "_hypothesis_pytestplugin",
                # The in-memory interpreter has no /dev/null for pytest's log handler.
                *(["--log-file", str(Path(work) / "pytest.log")] if not Path(os.devnull).exists() else []),
                "--capture=sys",
                "--import-mode=importlib",
                "--rootdir",
                work,
                str(path),
            ],
            plugins=[results],
        )
    return results.render(status)


def main():
    module = sys.stdin.buffer.read(MAX_BYTES + 1)
    print(json.dumps(run_suite(module)))


if __name__ == "__main__":
    main()
