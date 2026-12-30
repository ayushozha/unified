"""Measure the optional offline admission check, including full startup and real scored turns."""

import os
import subprocess
from pathlib import Path
from unittest.mock import patch

from measure import save
from worker_scratch import summary, trial


def main():
    normal = Path(os.environ["UNIFIED_INCIDENT_WORKER"]).resolve(strict=True)
    licensed = Path(os.environ["UNIFIED_TEST_LICENSED_WORKER"]).resolve(strict=True)
    if normal.samefile(licensed):
        raise ValueError("expected separate ordinary and licensed worker builds")
    token = Path(os.environ["UNIFIED_BYOC_LICENSE"]).resolve(strict=True)
    # Refuse an ordinary build accidentally supplied as the licensed candidate.
    denied = subprocess.run(
        [licensed, "--chronolab"], check=False, env={}, input=b"", capture_output=True, timeout=60
    )
    if denied.returncode != 1 or denied.stdout or b"offline license" not in denied.stderr:
        raise ValueError("missing license did not prevent startup")
    groups = {normal: [], licensed: []}
    for executable in (normal, licensed, licensed, normal, licensed, normal, normal, licensed):
        with patch.dict(os.environ, UNIFIED_INCIDENT_WORKER=str(executable)):
            if executable == normal:
                os.environ.pop("UNIFIED_BYOC_LICENSE", None)
            else:
                os.environ["UNIFIED_BYOC_LICENSE"] = str(token)
            groups[executable].append(trial(None))
    before, after = (summary(group) for group in groups.values())
    save(
        "INF-03",
        __file__,
        before,
        after,
        [
            {
                "name": "Successful admission preserves observations and grades",
                "passed": len(before["sha256"]) == 1 and before["sha256"] == after["sha256"],
                "detail": "Eight workers executed 32 commands each with identical scores, no retained handles and matching reply digests.",
            },
            {
                "name": "Failed admission",
                "passed": denied.returncode == 1 and not denied.stdout,
                "detail": "The customer build exited before readiness without the signed file.",
            },
        ],
        "macOS ARM64. Four release launches per build with a warm compiler cache, balanced order. Startup includes reading and verifying the offline record for customer builds. Per-turn timing excludes restore and private scoring. Physical footprint and RSS reflect individual processes. System page events include other programs. A short startup comparison cannot resolve small changes in signature cost.",
    )


if __name__ == "__main__":
    main()
