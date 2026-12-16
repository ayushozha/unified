"""Compare direct SQLite and SQLAlchemy transactions inside the same WASIX interpreter build."""

import hashlib
import json
import os
import sys
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint

IMAGES = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))
from wasix_image import python_image

COUNT = 129
ORM = (
    (IMAGES / "guest_database.py").read_text().split('if __name__ == "__main__":')[0]
    + """
engine = open_database()
Base.metadata.create_all(engine)

def insert_and_read(i, value):
    with Session(engine) as session, session.begin():
        session.add(Observation(id=i, value=value))
        return session.scalar(select(Observation.value).where(Observation.id == i))
"""
)
SQLITE = """
import sqlite3
db = sqlite3.connect('/workspace/direct.db', autocommit=False)
with db:
    db.execute("CREATE TABLE observations(id INTEGER PRIMARY KEY, value VARCHAR NOT NULL)")

def insert_and_read(i, value):
    with db:
        db.execute('INSERT INTO observations VALUES (?, ?)', (i, value))
        return db.execute('SELECT value FROM observations WHERE id=?', (i,)).fetchone()[0]
"""
LOOP = """
from time import perf_counter_ns
import json, sys

times, values = [], []
for i in range(int(sys.stdin.buffer.read())):
    value = f"record '{i}'"
    start = perf_counter_ns()
    values.append(insert_and_read(i, value))
    times.append(perf_counter_ns() - start)
print(json.dumps([times, values]))
"""


def trial(run, source):
    start = footprint()
    begin = perf_counter_ns()
    times, values = json.loads(run(source + LOOP, str(COUNT).encode()))
    elapsed = perf_counter_ns() - begin
    if values != [f"record '{i}'" for i in range(COUNT)] or len(times) != COUNT or min(times) <= 0:
        raise ValueError("unexpected transaction result")
    row = {
        "start": start,
        "live": footprint(),
        "setup_ns": elapsed - sum(times),
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
    }
    return dict(step_summary([row]), sha256=hashlib.sha256(json.dumps(values).encode()).hexdigest())


if __name__ == "__main__":
    with python_image("database", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
        before = trial(run, SQLITE)
        after = trial(run, ORM)
    save(
        "LNG-05",
        __file__,
        before,
        after,
        [
            {
                "name": "Transaction parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Inserted and retrieved {COUNT} identical bound strings in each guest.",
            },
        ],
        "One guest process per path. Separate private database files. One insert, read and commit per "
        "transaction. Guest timings exclude imports and account for commit. Setup includes interpreter, "
        "schema, transport and untimed work. Host memory is retained after return, not peak guest use. "
        "Compression was not tracked. Set WASMER_TEST_FILES and WASMER_RL_WHEELS as in the image guide.",
    )
