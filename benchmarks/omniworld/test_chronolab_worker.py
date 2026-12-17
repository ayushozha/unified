"""Bounded protocol and an actual eight-way episode with the release binary."""

import math
import os
import sys

import pytest
from chronolab_scenarios import scenario
from chronolab_worker import MAX_LINE, IncidentWorker, WorkerFault


@pytest.mark.parametrize("seconds", [0, -1, math.inf, math.nan, True])
def test_invalid_timeout(seconds):
    with pytest.raises(ValueError):
        IncidentWorker(timeout=seconds)


@pytest.mark.parametrize(
    "bad", ["time.sleep(5)", "sys.exit(2)", "print('bad json')", "print('x'*40000)", "print('[]')"]
)
def test_broken_worker_is_reaped(tmp_path, bad):
    binary = tmp_path / "test_worker"
    binary.write_text(f"""#!{sys.executable}
import sys,time
print('{{"ready":true,"max_line":{MAX_LINE},"slots":9}}',flush=True)
sys.stdin.readline()
{bad}
""")
    binary.chmod(0o700)
    with IncidentWorker(binary) as worker:
        worker.timeout = 0.5
        with pytest.raises(WorkerFault):
            worker.stats()
        assert worker.child.poll() is not None
        assert worker.child.stdin.closed and worker.child.stdout.closed


@pytest.mark.skipif("UNIFIED_INCIDENT_WORKER" not in os.environ, reason="needs verified guest fixtures")
def test_eight_live_lanes_and_cross_episode_reset():
    with IncidentWorker() as worker:
        with pytest.raises(ValueError, match="open an incident"):
            worker.grade()
        assert worker.stats()["saved"] == 0
        with pytest.raises(ValueError, match="line limit"):
            worker.turn("a" * MAX_LINE)
        first = worker.open(scenario("train", 0))
        with pytest.raises(ValueError, match="current state"):
            worker.grade()
        for index in (-1, True, worker.slots):
            with pytest.raises(ValueError, match="index"):
                worker.save(index)
        for op in ("reconcile", "settle"):
            assert worker.turn(f"<python>{op}()</python>")["ok"]
        worker.save(0)
        for slot in range(1, worker.slots):
            worker.restore(0)
            result = worker.turn(f"<sql>SELECT {slot}</sql>")
            assert result["turn"] == 3 and result["result"]["rows"] == [[slot]]
            worker.save(slot)
        assert worker.stats()["saved"] == worker.slots
        # Overwrite one slot with a terminal branch. Other slots are still active.
        end = worker.turn("<submit/>")
        assert end["done"] and end["turn"] == first["horizon"]
        grade = worker.grade()
        assert grade["reward"] == 2.0
        worker.save(1)
        worker.restore(4)
        assert worker.turn("<python>filter()</python>")["turn"] == 4
        worker.restore(1)
        assert worker.grade() == grade
        with pytest.raises(ValueError, match="current state"):
            worker.turn("<submit/>")
        worker.release(4)
        with pytest.raises(ValueError, match="empty"):
            worker.restore(4)
        second = worker.open(scenario("evaluation", 4))
        assert first["columns"] != second["columns"]
        assert worker.stats()["saved"] == 0
        with pytest.raises(ValueError, match="empty"):
            worker.restore(1)
        assert worker.turn("<submit/>")["ok"] is False
        stats = worker.stats()
        # Five other calls plus one query per non-root slot.
        assert stats["turns"] == 5 + (worker.slots - 1) and min(stats["memory"]) > 0
    assert worker.child.returncode == 0


@pytest.mark.parametrize("greeting", ["print('bad input')", "print('{}')", "import time; time.sleep(5)"])
def test_invalid_startup_is_a_worker_failure(tmp_path, greeting):
    binary = tmp_path / "test_worker"
    binary.write_text(f"#!{sys.executable}\n{greeting}\n")
    binary.chmod(0o700)
    with pytest.raises(WorkerFault):
        IncidentWorker(binary, timeout=0.5)
