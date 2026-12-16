"""Exercise complete streaming estimators in the installed Python SDK guest."""

import json
from pathlib import Path

import pytest
from wasix_image import python_image


@pytest.fixture(scope="module")
def result(fixtures, cache):
    source = (Path(__file__).resolve().parents[6] / "benchmarks/omniworld/chronolab.py").read_text()
    checks = """
s=open_stream(13)
start=s.fingerprint()
count=s.advance(False)
changed=s.fingerprint()
s.db.execute("ROLLBACK TO crisis")
saved=s.fingerprint()["sql"]
s.db.close()

s=open_stream(13)
repeat=s.fingerprint()
# A batch with no eligible labels must leave the classifier and scaler untouched.
s.events=iter([(2,telemetry(s.rng,BATCH),np.ones(BATCH,dtype=bool))])
empty=s.advance(True)
filtered=s.fingerprint()
s.db.close()

s=open_stream(17)
different=s.fingerprint()
s.turn=ROWS//BATCH
data=telemetry(s.rng,BATCH)
s.events=iter([(s.turn+1,data,np.zeros(BATCH,dtype=bool))])
tail=s.frame.loc[BATCH:,FEATURES].to_numpy(copy=True)
s.advance(True)
wrapped=np.array_equal(s.frame.loc[:BATCH-1,FEATURES].to_numpy(),data)
unchanged=np.array_equal(s.frame.loc[BATCH:,FEATURES].to_numpy(),tail)
s.db.close()
print(json.dumps([PACKAGES,[len(s.frame),count],start,changed,saved,repeat,empty,filtered,
                  different,bool(wrapped),bool(unchanged)]))
"""
    with python_image("chronolab", fixtures, cache, timeout_ms=240_000) as run:
        return json.loads(run(source + checks))


def test_real_estimators_and_transaction(result):
    versions, sizes, start, changed, saved, *_ = result
    assert versions == ["2.5.1", "3.0.4", "1.8.0", "3.53.3"]
    assert sizes == [25_000, 500]
    assert all(start[k] != changed[k] for k in start)
    assert start["sql"][0] and saved == start["sql"]


def test_all_labels_disputed(result):
    start = result[2]
    repeat, empty, filtered = result[5:8]
    assert repeat == start and empty == 0
    assert filtered["sql"][1][-1][1] == 0
    for key in ("model", "scale"):
        assert filtered[key] == start[key]
    assert filtered["stream"] != start["stream"]


def test_seed_and_window_rollover(result):
    different, wrapped, unchanged = result[8:]
    assert result[2]["frame"] != different["frame"]
    assert wrapped and unchanged
