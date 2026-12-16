"""Verify real transactions through WASIX Python and a private SQLite file."""

import json
from pathlib import Path

import pytest
from wasix_image import python_image

SOURCE = Path(__file__).with_name("guest_database.py").read_text()


@pytest.fixture(scope="module")
def db_image(fixtures, cache):
    with python_image("database", fixtures, cache) as run:
        yield run


@pytest.fixture
def database(db_image):
    db_image("from pathlib import Path; Path('/workspace/observations.db').unlink(missing_ok=True)")
    return db_image


def test_commit_and_reopen_in_another_process(database):
    rows = [{"id": 3, "value": "α '); --"}, {"id": 1, "value": "line\ntwo"}]
    assert json.loads(database(SOURCE, json.dumps(rows).encode())) == list(reversed(rows))
    actual = database("""import sqlite3, json
db = sqlite3.connect('/workspace/observations.db')
try:
    print(json.dumps(db.execute('SELECT id, value FROM observations ORDER BY id').fetchall()))
finally:
    db.close()
""")
    assert json.loads(actual) == [[1, "line\ntwo"], [3, "α '); --"]]


def test_duplicate_rolls_back_entire_batch(database):
    initial = [{"id": 6, "value": "keep"}]
    database(SOURCE, json.dumps(initial).encode())
    failed = [{"id": 5, "value": "discard"}, {"id": 6, "value": "duplicate"}]
    with pytest.raises(RuntimeError, match="IntegrityError"):
        database(SOURCE, json.dumps(failed).encode())
    result = json.loads(database(SOURCE, b"[]"))
    assert [row for row in result if row["id"] in {5, 6}] == initial


def test_nested_transaction_and_fresh_workspace(database, fixtures, cache):
    nested = (
        SOURCE.split('if __name__ == "__main__":')[0]
        + """
import sqlalchemy, sqlite3
from sqlalchemy.exc import IntegrityError

engine = open_database()
Base.metadata.create_all(engine)
with Session(engine) as session, session.begin():
    session.add(Observation(id=21, value="outer"))
    try:
        with session.begin_nested():
            session.add(Observation(id=21, value="inner"))
    except IntegrityError:
        pass
    else:
        raise AssertionError("expected duplicate key failure")
    session.add(Observation(id=22, value="after"))
with Session(engine) as session:
    values = session.scalars(select(Observation.value).where(Observation.id.in_([21,22])).order_by(Observation.id))
    print(json.dumps([sqlalchemy.__version__, sqlite3.sqlite_version, list(values)]))
engine.dispose()
"""
    )
    assert json.loads(database(nested)) == ["2.1.10", "3.50.4", ["outer", "after"]]
    with python_image("database", fixtures, cache) as run:
        assert json.loads(run(SOURCE, b"[]")) == []
