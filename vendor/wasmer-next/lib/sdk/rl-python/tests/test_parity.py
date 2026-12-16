"""Exercise the actual installed command with clean and divergent recordings."""

import json
from pathlib import Path
import subprocess
import sys

import pytest
import wasmer_rl

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"


def episode(seed):
    return {"seed": seed, "initial": seed, "steps": [
        {"action": 1, "observation": seed + 1, "reward": 1.0, "terminated": False, "truncated": False},
        {"action": 2, "observation": seed + 3, "reward": 2.0, "terminated": True, "truncated": False},
    ]}


def test_installed_cli_verifies_a_thousand_runs_and_fails_closed(tmp_path):
    exe = Path(sys.executable).with_name("wasmer-rl")
    log = tmp_path / "cases.jsonl"
    records = [json.dumps(episode(seed)) for seed in range(100, 1100)]

    def check(status):
        log.write_text("\n".join(records))
        result = subprocess.run([exe, "verify-parity", SOURCE, log, "--expect-runs", "1000"],
                                capture_output=True, text=True, timeout=30)
        assert result.returncode == status, result.stderr
        return result.stdout

    assert json.loads(check(0)) == {"runs": 1000, "matched": 1000, "failed": 0, "first_mismatch": None}
    bad = episode(500)
    bad["steps"][1]["terminated"] = False
    records[400] = json.dumps(bad)
    result = json.loads(check(1))
    assert result["matched"] == 999 and result["failed"] == 1
    assert result["first_mismatch"] == {"run": 401, "step": 2, "field": "terminated"}
    records.pop()
    assert check(2) == ""
    records.append("{")
    assert check(2) == ""


def test_replay_rejects_drift_and_identifies_guest_failures(tmp_path):
    program = wasmer_rl.Program(SOURCE.read_bytes())
    log = tmp_path / "cases.jsonl"
    item = episode(12)
    item["steps"][0]["action"] = -1
    log.write_text(json.dumps(item))
    result = json.loads(program.verify_parity(log))
    assert result["first_mismatch"] == {"run": 1, "step": 1, "field": "execution"}
    item["steps"][0]["score"] = 1
    log.write_text(json.dumps(item))
    with pytest.raises(ValueError, match="line 1"):
        program.verify_parity(log)
