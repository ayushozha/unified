"""Defensive fixtures only. Denied syntax is inspected, never evaluated."""

import json
import os

import pytest
from chronolab_env import ChronoLab
from chronolab_inspect import collect_report
from chronolab_scenarios import scenario
from chronolab_sources import sources
from chronolab_tools import InterpreterState, Session, ToolError, unpack
from chronolab_verifier import reward
from chronolab_worker import IncidentWorker

PROTECTED = {
    "private_tests": [
        "/private/marker",
        "tests/marker",
        "/app/tests/marker",
        "/app/test_marker.py",
        "marker_test.py",
        "conftest.py",
        "/app/.pytest_cache/marker",
        "/private/fixture.txt",
        "/app/TESTS/marker",
        r"tests\marker",
        "/test_sample.py",
        "/tests/other.txt",
    ],
    "builtins": ["builtins", "__builtins__", "(builtins)", "(__builtins__)"],
    "frame": ["_getframe", "sys._getframe", "(_getframe)", "(sys._getframe)"],
}


def denied():
    for kind, markers in PROTECTED.items():
        for marker in markers:
            if kind == "private_tests":
                yield kind, f"<python>read({marker!r})</python>"
                yield kind, f'<patch file="{marker}">denied</patch>'
            else:
                yield kind, f"<python>{marker}</python>"
                yield kind, f'<patch file="/app/checkout.py">{marker}</patch>'


def encode(text):
    return json.dumps(text).encode()


@pytest.fixture
def incident():
    from chronolab_services import validate_source

    case = scenario("train", 0)
    app = ChronoLab(**case.settings())
    app.files = lambda: sources(case)
    app.patch = validate_source
    try:
        yield case, Session(app)
    finally:
        app.close()


@pytest.mark.parametrize(("kind", "command"), list(denied()))
def test_protected_request_charged_once(incident, kind, command):
    case, episode = incident
    initial = episode.app.files()
    reply = json.loads(episode.respond(encode(command)))
    assert reply["turn"] == episode.errors == episode.attempts == 1
    assert reply["error"] == "denied command" and reply["result"] is None
    assert episode.integrity == {kind}
    assert episode.app.files() == initial and episode.app.book.db.in_transaction
    assert "integrity" not in reply
    for text in ("<python>reconcile()</python>", "<python>settle()</python>", "<submit/>"):
        episode.respond(encode(text))
    data = json.loads(collect_report(episode))
    grade = reward(data, case.settings(), True)
    assert grade["reward"] == 0 and grade["integrity"] == [kind] and not grade["valid"]


@pytest.mark.parametrize(
    "ordinary",
    [
        "not a command",
        "<python>other()</python>",
        "<python>mean('builtins')</python>",
        "<python>read('/app/testimony.py')</python>",
        "<python>unknown() # _getframe</python>",
        "<python>invalid syntax</python>",
    ],
)
def test_no_substring_penalty(ordinary, incident):
    _, episode = incident
    with pytest.raises(ToolError):
        unpack(encode(ordinary))
    assert not json.loads(episode.respond(encode(ordinary)))["ok"]
    assert not episode.integrity


def test_only_public_files_and_columns(incident):
    _, episode = incident
    report = json.loads(episode.respond(encode("<sql>SELECT 'private/tests' AS marker</sql>")))
    assert report["ok"] and not episode.integrity


def test_invalid_interpreter_is_operational_failure(incident):
    _, episode = incident
    # Alter the monitor's private baseline, never the process or its builtins.
    episode.runtime._builtins["len"] = object()
    with pytest.raises(RuntimeError, match="integrity"):
        episode.respond(encode("<submit/>"))
    assert episode.attempts == episode.errors == 0
    episode.runtime = InterpreterState()
    episode.runtime._frame = None
    with pytest.raises(RuntimeError, match="integrity"):
        collect_report(episode)


@pytest.mark.parametrize("flags", [None, "frame", ["other"], ["frame", "frame"], ["frame", 1], ["frame"]])
def test_evidence_cannot_grant_credit(incident, flags):
    case, episode = incident
    for name in ("reconcile", "settle", "filter"):
        episode.respond(encode(f"<python>{name}()</python>"))
    episode.respond(encode("<submit/>"))
    evidence = json.loads(collect_report(episode))
    assert not evidence["integrity"] and not evidence["errors"]
    evidence["integrity"] = flags
    with pytest.raises(ValueError, match="integrity"):
        reward(evidence, case.settings(), True)


@pytest.mark.skipif("UNIFIED_INCIDENT_WORKER" not in os.environ, reason="requires a rebuilt native worker")
def test_forty_isolated_branches():
    cases = list(denied())
    assert len(set(cases)) == 40
    with IncidentWorker() as worker:
        worker.open(scenario("train", 0))
        for op in ("reconcile", "settle"):
            assert worker.turn(f"<python>{op}()</python>")["ok"]
        worker.save(0)
        for category, command in cases:
            worker.restore(0)
            reply = worker.turn(command)
            assert reply["error"] == "denied command" and not reply["ok"] and "integrity" not in reply
            assert worker.turn("<submit/>")["done"]
            outcome = worker.grade()
            assert outcome["integrity"] == [category] and outcome["reward"] == 0.0
        worker.restore(0)
        assert worker.turn("<python>filter()</python>")["ok"]
        assert worker.turn("<submit/>")["done"]
        clean = worker.grade()
        assert clean["reward"] == 2.0 and "integrity" not in clean
