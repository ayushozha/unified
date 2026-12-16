"""Check separate pandas branches, live SQL registration and numeric boundaries in WASIX."""

import json
from pathlib import Path

import pytest
from wasix_image import python_image


@pytest.fixture(scope="module")
def result(fixtures, cache):
    # One guest interpreter for the full query sequence, including error recovery.
    library = (
        Path(__file__).with_name("guest_analytics.py").read_text().split('if __name__ == "__main__":')[0]
    )
    check = """
rows = [["a",1],["λ",None],["a",3],["q'uote",-8],["q'uote",2]]
original = frame(rows)
left = original.copy(deep=False)
right = original.copy(deep=False)
left.loc[0,"amount"] = 9
right.loc[2,"amount"] = -1

def pair(db, table):
    return [aggregate_frame(table),aggregate_database(db,table)]

with connect() as db:
    out = {"versions":[pd.__version__,duckdb.__version__]}
    try:
        db.execute("SELECT * FROM no_such_table")
    except duckdb.CatalogException:
        out["missing"] = True
    out["left"] = pair(db, left)
    out["right"] = pair(db, right)
    out["original"] = pair(db, original)
    out["empty"] = pair(db, frame([]))
    out["precise"] = pair(db, frame([["big",2**53+1],["big",None]]))
    out["views"] = db.execute("SHOW TABLES").fetchall()
    out["rejected"] = []
    for bad in ([["z",True]], [["x",1.0]], [[None,5]], [["t",MAX_TOTAL],["t",1]], [[1]], {}):
        try:
            frame(bad)
        except ValueError:
            out["rejected"].append(True)
        else:
            out["rejected"].append(False)
print(json.dumps(out))
"""
    with python_image("analytics", fixtures, cache, timeout_ms=240_000) as run:
        return json.loads(run(library + check))


def test_branches_are_independent(result):
    assert result["versions"] == ["3.0.4", "1.5.5+wasix.2"]
    for name, total in [("left", 12), ("right", 0), ("original", 4)]:
        expected = [["a", 2, total], ["q'uote", 2, -6], ["λ", 0, 0]]
        assert result[name] == [expected, expected]


def test_exact_totals_and_empty_data(result):
    assert result["empty"] == [[], []]
    assert result["precise"] == [[["big", 1, 2**53 + 1]]] * 2
    assert result["rejected"] == [True] * 6


def test_connection_reuse_and_cleanup(result):
    assert result["missing"] is True
    assert result["views"] == []
