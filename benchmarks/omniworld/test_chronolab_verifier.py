"""Check independent reconstruction and detection of mismatched public evidence."""

import json
import sqlite3
from copy import deepcopy
from dataclasses import replace

import pytest
from chronolab_env import ChronoLab
from chronolab_inspect import collect_report
from chronolab_scenarios import scenario
from chronolab_sources import sources
from chronolab_tools import Session
from chronolab_verifier import accounts_ok, model_auc, private_checks, reward


def report(case, commands):
    app = ChronoLab(**case.settings())
    app.files = lambda: sources(case)
    episode = Session(app)
    try:
        with pytest.raises(RuntimeError, match="completed"):
            collect_report(episode)
        for command in commands:
            episode.respond(json.dumps(command).encode())
        assert not app.done or episode.attempts <= case.horizon
        record = json.loads(collect_report(episode))
        assert app.book.db.in_transaction
        with pytest.raises(sqlite3.OperationalError):
            app.book.db.execute("UPDATE orders SET settled=NULL")
        return record
    finally:
        app.close()


REPAIR = [
    "<python>reconcile()</python>",
    "<python>settle()</python>",
    "<python>filter()</python>",
    "<submit/>",
]


@pytest.fixture(scope="module")
def complete():
    case = scenario("train", 0)
    return case, report(case, REPAIR)


@pytest.mark.parametrize(("split", "index"), [("train", 0), ("evaluation", 0), ("evaluation", 4)])
def test_private_checks_on_each_physical_schema(split, index):
    case = scenario(split, index)
    data = report(case, REPAIR)
    assert accounts_ok(data, case.settings())
    auc = model_auc(data, case.seed)
    assert 0.85 <= auc <= 1.0
    assert model_auc(data, case.seed) == auc
    assert reward(data, case.settings(), True)["reward"] == 2.0


def test_unresolved_or_late_orders():
    case = replace(scenario("train", 0), horizon=6)
    for calls in [
        ["<python>observe()</python>"] * 4 + ["<submit/>"],
        [REPAIR[0], REPAIR[2], REPAIR[2], REPAIR[1], "<submit/>"],
    ]:
        assert not accounts_ok(report(case, calls), case.settings())


@pytest.mark.parametrize("table", ["accounts", "ledger", "incidents", "orders", "inventory_lots"])
def test_reject_bad_record(complete, table):
    case, data = deepcopy(complete)
    data["ledger"][table][0][-1] += 1
    assert not accounts_ok(data, case.settings())


def test_duplicate_or_missing_row(complete):
    case, record = complete
    for name in record["ledger"]:
        for delta in (-1, 1):
            data = deepcopy(record)
            rows = data["ledger"][name]
            if delta > 0:
                rows.append(rows[0])
            else:
                rows.pop()
            assert not accounts_ok(data, case.settings())


def test_failed_tools_and_reversed_model_are_scored_independently(complete):
    case, data = deepcopy(complete)
    data["errors"] = 1
    data["coef"] = [-x for x in data["coef"]]
    outcome = reward(data, case.settings(), False)
    assert not outcome["valid"] and not outcome["services"]
    assert outcome["auc"] < 0.15 and outcome["reward"] == 0.5
    data["scale"][0] = 0
    with pytest.raises(ValueError):
        model_auc(data, case.seed)


def test_no_host_execution_of_private_service_cases(complete):
    with pytest.raises(RuntimeError, match="guest"):
        private_checks(complete[1]["files"])
