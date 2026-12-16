"""Compare pandas and DuckDB aggregates over the same integer data in a private guest."""

import json
import sys

import duckdb
import pandas as pd

MAX_TOTAL = (1 << 63) - 1
QUERY = """SELECT label, count(amount), coalesce(sum(amount), 0)
           FROM observations GROUP BY label ORDER BY label"""


def connect():
    return duckdb.connect(":memory:", config={"threads": "1", "enable_external_access": "false"})


def frame(rows):
    """Create a nullable integer column without rounding large integers through a float."""
    if not isinstance(rows, list) or any(not isinstance(row, (list, tuple)) or len(row) != 2 for row in rows):
        raise ValueError("expected an array of pairs")
    labels, amounts = [], []
    magnitude = 0
    for label, value in rows:
        if not isinstance(label, str) or (value is not None and type(value) is not int):
            raise ValueError("expected a text label and an integer or null")
        if value is not None:
            magnitude += abs(value)
            if magnitude > MAX_TOTAL:
                raise ValueError("batch exceeds the signed 64-bit sum bound")
        labels.append(label)
        amounts.append(value)
    return pd.DataFrame(
        {"label": pd.array(labels, dtype="string"), "amount": pd.array(amounts, dtype="Int64")}
    )


def aggregate_frame(data):
    grouped = data.groupby("label", sort=True)["amount"].agg(["count", "sum"])
    return [(label, int(n), int(total)) for label, n, total in grouped.itertuples()]


def aggregate_database(db, data):
    db.register("observations", data)
    try:
        return db.execute(QUERY).fetchall()
    finally:
        db.unregister("observations")


if __name__ == "__main__":
    data = frame(json.load(sys.stdin))
    with connect() as db:
        totals = aggregate_database(db, data)
    if totals != aggregate_frame(data):
        raise ValueError("different totals from pandas and DuckDB")
    print(json.dumps(totals))
