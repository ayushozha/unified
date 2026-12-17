"""Exercise bounded tools against live, open SQLite and model state."""

import json
import sqlite3

import pytest
from chronolab_env import ChronoLab
from chronolab_tools import MAX_INPUT, MAX_ROWS, Session, ToolError, query, unpack


@pytest.fixture
def db():
    connection = sqlite3.connect(":memory:", isolation_level=None)
    connection.execute("CREATE TABLE orders(id INTEGER PRIMARY KEY, total INTEGER)")
    connection.execute("BEGIN")
    connection.execute("SAVEPOINT incident")
    connection.executemany("INSERT INTO orders VALUES (?,?)", [(i, i * 100) for i in range(64)])
    try:
        yield connection
    finally:
        connection.close()


def test_active_statement_has_bounded_output_and_no_persistent_limits(db):
    previous = db.getlimit(sqlite3.SQLITE_LIMIT_LENGTH)
    assert query(db, "SELECT COUNT(*), sum(total) FROM orders")["rows"] == [(64, 201600)]
    detail = query(db, "SELECT id,total FROM orders ORDER BY id")
    assert detail["more"] and len(detail["rows"]) == MAX_ROWS
    assert detail["columns"] == ["id", "total"]
    assert db.in_transaction
    assert db.getlimit(sqlite3.SQLITE_LIMIT_LENGTH) == previous
    db.execute("ROLLBACK TO incident")
    assert db.execute("select count(*) from orders").fetchone() == (0,)


@pytest.mark.parametrize(
    "text",
    [
        "UPDATE orders SET total=1",
        "ROLLBACK",
        "COMMIT",
        "PRAGMA user_version",
        "SELECT * FROM sqlite_master",
        "SELECT total FROM orders; COMMIT",
        "SELECT random()",
        "SELECT ?1",
        "SELECT sum(a.total*b.total*c.total) FROM orders a, orders b, orders c",
        "SELECT 1e999",
        "SELECT x'FF'",
        "SELECT group_concat(total) FROM orders",
        "SELECT missing FROM orders",
    ],
)
def test_denied_or_expensive_query_preserves_transaction(db, text):
    with pytest.raises(ToolError):
        query(db, text)
    assert db.in_transaction
    assert db.execute("SELECT count(*) FROM orders").fetchone() == (64,)
    db.execute("UPDATE orders SET total=0")
    assert query(db, "select sum(total) from orders")["rows"] == [(0,)]


@pytest.mark.parametrize(
    "bad",
    [
        b"{}",
        b"[]",
        b"null",
        b"\xff",
        b"1" * (MAX_INPUT + 1),
        b'""',
        b'"<sql></sql>"',
        b'"<submit/><submit/>"',
        json.dumps("<python>mean(1)</python>").encode(),
        json.dumps("<python>settle() or reconcile()</python>").encode(),
        json.dumps("<python>mean('bad column')</python>").encode(),
        json.dumps("<python>other()</python>").encode(),
        json.dumps('<patch file="/app/missing.py">...</patch>').encode(),
    ],
)
def test_reject_malformed_commands(bad):
    with pytest.raises(ToolError):
        unpack(bad)


def test_turns_include_rejected_attempts_and_submission_completes_market():
    app = ChronoLab(100, horizon=6)
    try:
        session = Session(app)

        def call(text):
            return json.loads(session.respond(json.dumps(text).encode()))

        assert call("<submit/>")["ok"] is False
        assert call("<python>reconcile()</python>")["turn"] == 2
        assert call("<python>settle()</python>")["ok"]
        assert call("<python>mean('order_amount')</python>")["result"] > 0
        end = call("<submit/>")
        assert end["submitted"] and end["done"] and end["turn"] == 6
        assert session.attempts == 5 and session.errors == 1
        assert not app.book.db.execute("SELECT * FROM incidents WHERE resolved IS NULL").fetchall()
        state = app.stream.fingerprint()
        with pytest.raises(RuntimeError, match="ended"):
            call("<submit/>")
        assert app.stream.fingerprint() == state and session.attempts == 5
    finally:
        app.close()


def test_failure_of_operating_action_is_visible_to_agent():
    app = ChronoLab(0, horizon=4)
    try:
        session = Session(app)
        response = json.loads(session.respond(b'"<python>settle()</python>"'))
        assert not response["ok"] and response["turn"] == 1
        assert session.errors == 1 and app.book.db.in_transaction
        assert query(app.book.db, "SELECT count(*) FROM orders WHERE settled IS NULL")["rows"] == [(4,)]
    finally:
        app.close()
