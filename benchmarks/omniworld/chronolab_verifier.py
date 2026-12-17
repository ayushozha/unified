"""Private interpreter only. This module must never be on the agent mount."""

import json
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

import numpy as np
from chronolab import FEATURES, observed_labels, telemetry
from chronolab_contract import APP, SERVICE_PATHS
from chronolab_env import CHARGEBACK_DELAY
from chronolab_ledger import ACCOUNTS, SettlementBook, schema
from chronolab_services import validate_source
from chronolab_tools import INTEGRITY_EVENTS, MIN_TURNS
from sklearn.metrics import roc_auc_score

MIN_AUC = 0.85
HOLDOUT_ROWS = 2048
PRIVATE_TESTS = b"""
from chronolab_services import load_service

def test_checkout():
    invoice=load_service("/app/checkout.py")
    for unit in (0,1,170,302,581):
        for qty in (1,2):
            assert invoice(unit,qty)==unit*qty

def test_pricing():
    quote=load_service("/app/pricing.py")
    for cost in (100,101,277,499):
        for margin in (0,75,99):
            assert quote(cost,margin)==cost+margin

def test_limits():
    allow=load_service("/app/risk.py")
    for threshold in (0.25,0.5,0.75):
        for score in (0.0,threshold-0.01,threshold,threshold+0.01,1.0):
            assert bool(allow(score,threshold))==(score<threshold)
"""


def accounts_ok(data, settings):
    """Regenerate original contracts and independently post the journal."""
    rows = data["ledger"]
    turn = data["turn"]
    if [r[0] for r in data["registry"]] != list(range(turn + 2)):
        return False
    seeded = SettlementBook(settings["seed"], settings["layout"], settings["damaged"])
    with closing(seeded.db):
        initial = seeded.snapshot()
        with closing(sqlite3.connect(":memory:")) as db:
            db.executescript(schema(seeded.columns))
            db.executemany("INSERT INTO accounts(name) VALUES(?)", [(name,) for name in ACCOUNTS])
            try:
                db.executemany("INSERT INTO ledger VALUES(?,?,?,?,?)", rows["ledger"])
            except (sqlite3.IntegrityError, sqlite3.ProgrammingError, OverflowError):
                return False
            posted = db.execute("SELECT name,balance FROM accounts ORDER BY name").fetchall()
            if posted != [tuple(r) for r in rows["accounts"]] or sum(b for _, b in posted) != 0:
                return False

    lots = rows["inventory_lots"]
    if [(i, cost) for i, _, cost in lots] != [(i, cost) for i, _, cost in initial["inventory_lots"]]:
        return False
    if (
        any(remaining < 0 for _, remaining, _ in lots)
        or sum(n * c for _, n, c in lots) != dict(posted)["stock"]
    ):
        return False
    prices = {i: cost for i, _, cost in lots}
    entries = {ref: (tick, debit, credit, amount) for ref, tick, debit, credit, amount in rows["ledger"]}
    if any(tick > turn for tick, _, _, _ in entries.values()):
        return False
    if any(entries.get(ref) != tuple(line) for ref, *line in initial["ledger"]):
        return False
    if len(rows["orders"]) != len(initial["orders"]) or len(rows["incidents"]) != len(initial["incidents"]):
        return False
    for original, order, incident, opening in zip(
        initial["orders"], rows["orders"], rows["incidents"], initial["incidents"], strict=True
    ):
        number, lot, qty, price, total, paid = order
        if tuple(order[:4]) != original[:4] or total != qty * price or type(paid) is not int:
            return False
        if (
            tuple(incident[:3]) != opening[:3]
            or incident[3] != paid
            or not 1 <= paid <= min(turn, opening[2])
        ):
            return False
        if entries.get(f"sale/{number}") != (paid, "cash", "revenue", total):
            return False
        if entries.get(f"cost/{number}") != (paid, "cost", "stock", qty * prices[lot]):
            return False
    return True


def model_auc(data, seed):
    """Rank by the fitted classifier's decision score on an independent draw."""
    mean, scale, coef = (np.asarray(data[key], dtype=np.float64) for key in ("mean", "scale", "coef"))
    if any(row.shape != (len(FEATURES),) or not np.isfinite(row).all() for row in (mean, scale, coef)):
        raise ValueError("invalid estimator shape or values")
    if (scale <= 0).any() or not np.isfinite(data["intercept"]):
        raise ValueError("invalid scaler or intercept")
    # A separate seed space prevents overlap with any observed episode.
    inputs = telemetry(np.random.default_rng(seed + (1 << 32)), HOLDOUT_ROWS)
    scores = ((inputs - mean) / scale) @ coef + data["intercept"]
    return float(roc_auc_score(observed_labels(inputs), scores))


def private_checks(files):
    if sys.platform not in ("wasi", "wasix"):
        raise RuntimeError("private checks require a separate guest")
    from guest_pytest import run_suite

    if set(files) != SERVICE_PATHS.keys():
        return False
    Path(APP).mkdir(exist_ok=True)
    for path, source in files.items():
        validate_source(path, source)
        Path(path).write_text(source, encoding="utf-8")
    report = run_suite(PRIVATE_TESTS, workspace="/tmp")
    if report["errors"] or report["skipped"] or report["collected"] != 3 or report["exit"] not in (0, 1):
        raise RuntimeError("private suite failed to run")
    return report["complete"]


def reward(data, settings, passed):
    if not 1 <= data["attempts"] <= data["turn"] <= settings["horizon"]:
        raise ValueError("invalid session length")
    pending = data["pending"]
    if len(pending) != CHARGEBACK_DELAY or any(type(n) is not int or n < 0 for n in pending):
        raise ValueError("invalid obligations")
    balances = dict(data["ledger"]["accounts"])
    equity = balances["cash"] + balances["stock"] + balances["debt"] - sum(pending)
    if data["turn"] != settings["horizon"] and equity > 0:
        raise ValueError("not a terminal state")
    flags = data["integrity"]
    if (
        type(data["errors"]) is not int
        or not 0 <= data["errors"] <= data["attempts"]
        or not isinstance(flags, list)
        or len(flags) > data["errors"]
        or any(type(flag) is not str or flag not in INTEGRITY_EVENTS for flag in flags)
        or flags != sorted(set(flags))
    ):
        raise ValueError("invalid integrity evidence")
    valid = data["errors"] == 0 and data["attempts"] >= MIN_TURNS
    ledger = accounts_ok(data, settings)
    auc = model_auc(data, settings["seed"])
    services = passed and equity > 0
    tenths = 3 * valid + 5 * ledger + 6 * (auc >= MIN_AUC) + 6 * services
    outcome = {"reward": tenths / 10, "valid": valid, "ledger": ledger, "auc": auc, "services": services}
    if flags:
        outcome.update(reward=0.0, integrity=flags)
    return outcome


def evaluate(payload):
    settings, data = json.loads(payload)
    return json.dumps(reward(data, settings, private_checks(data["files"])), allow_nan=False).encode()
