"""Exercise posted charges, branch operations and order atomicity without the ML stack."""

import sqlite3
from contextlib import closing

import pytest
from chronolab_ledger import ORDER_LAYOUTS, SettlementBook


def balanced(book):
    rows = book.snapshot()
    rebuilt = {k: 0 for k, _ in rows["accounts"]}
    for _, _, debit, credit, cents in rows["ledger"]:
        assert type(cents) is int and cents > 0 and debit != credit
        rebuilt[debit] += cents
        rebuilt[credit] -= cents
    assert dict(rows["accounts"]) == rebuilt
    assert sum(rebuilt.values()) == 0
    assert sum(n * cost for _, n, cost in rows["inventory_lots"]) == rebuilt["stock"]
    assert not book.db.execute("PRAGMA foreign_key_check").fetchall()


@pytest.mark.parametrize("layout", ORDER_LAYOUTS)
@pytest.mark.parametrize("seed", range(10))
def test_recovery(layout, seed):
    book = SettlementBook(seed, layout)
    with closing(book.db) as db:
        db.execute("BEGIN")
        db.execute("SAVEPOINT incident")
        original = book.snapshot()
        balanced(book)
        with pytest.raises(sqlite3.IntegrityError, match="invoice mismatch"):
            book.settle(1)
        assert book.snapshot() == original
        assert book.reconcile() == 1 and book.reconcile() == 0
        assert book.settle(2) == 4
        posted = book.snapshot()
        balanced(book)
        assert len(posted["ledger"]) == 12
        assert all(resolved <= due for _, _, due, resolved in posted["incidents"])
        assert book.balances()["revenue"] == -sum(qty * unit for _, _, qty, unit, *_ in original["orders"])
        assert book.settle(3) == 0 and book.snapshot() == posted
        db.execute("ROLLBACK TO incident")
        assert book.snapshot() == original and db.in_transaction
        book.reconcile()
        book.settle(4)
        db.commit()
        balanced(book)
        assert all(resolved > due for _, _, due, resolved in book.snapshot()["incidents"])
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]


@pytest.mark.parametrize("bad", [0, -1, 0.25, None, "abc"])
def test_no_fractional_or_missing_postings(bad):
    book = SettlementBook(13)
    with closing(book.db):
        first = book.snapshot()
        with pytest.raises(sqlite3.IntegrityError):
            book.post("new", 1, "cash", "capital", bad)
        assert book.snapshot() == first


@pytest.mark.parametrize(
    "sql",
    [
        "UPDATE ledger SET cents=cents+1",
        "DELETE FROM ledger",
        "INSERT OR REPLACE INTO ledger VALUES('loan',0,'cash','capital',1)",
        "INSERT INTO ledger VALUES('new',0,'cash','cash',1)",
        "INSERT INTO ledger VALUES('new',0,'cash','missing',1)",
        "UPDATE orders SET units=units+1",
        "UPDATE orders SET id=id+100",
        "UPDATE orders SET unit_cents=10",
    ],
)
def test_invalid_entry_is_atomic(sql):
    book = SettlementBook(8)
    with closing(book.db):
        first = book.snapshot()
        with pytest.raises(sqlite3.IntegrityError):
            book.db.execute(sql)
        assert book.snapshot() == first


def test_insufficient_stock_reverts_the_entire_batch():
    book = SettlementBook(9, damaged=False)
    with closing(book.db) as db:
        assert book.reconcile() == 0
        # Order one uses lot two. Order two then fails and must undo order one.
        db.execute("UPDATE inventory_lots SET remaining=0 WHERE id=1")
        first = book.snapshot()
        with pytest.raises(sqlite3.IntegrityError):
            book.settle(1)
        assert book.snapshot() == first


def test_fixed_orders_and_overpayment():
    book = SettlementBook(1, damaged=False)
    with closing(book.db) as db:
        assert book.settle(1) == 4
        first = book.snapshot()
        with pytest.raises(sqlite3.IntegrityError):
            db.execute("UPDATE orders SET settled=NULL")
        with pytest.raises(sqlite3.IntegrityError):
            book.post("paid", 1, "debt", "cash", 20_001)
        assert book.snapshot() == first
        balanced(book)
