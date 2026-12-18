"""Irreversible host tools in a real WASIX Python guest land in the side-effect ledger once."""

import hashlib
import os
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest
from wasmer_rl import EffectLedger, WorldConfig

pytestmark = pytest.mark.skipif(EffectLedger is None, reason="side-effect ledgers need a Unix host")

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
PYTHON = ROOT / "examples/python--python@3.13.5.webc"
SHA = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
CODE = """a = external_lookup('lookup', b'price?')
result = external_lookup('send_email', b'to=user@example.test;' + a)
"""


@pytest.fixture(scope="module")
def package():
    raw = PYTHON.read_bytes()
    assert hashlib.sha256(raw).hexdigest() == SHA
    return raw


@pytest.fixture(scope="module")
def guest(package):
    with WorldConfig(timeout_ms=45000).sandbox([package]) as sandbox:
        yield sandbox


def tools(sent):
    def send(request):
        sent.append(request)
        return b"queued:" + request

    return {"lookup": lambda _: b"42", "send_email": send}


def test_irreversible_call_survives_rewind_and_fork(guest, tmp_path):
    path = tmp_path / "effects.wlkl"
    ledger = EffectLedger(path, agent="agent-7")
    main = ledger.scope(branch="main", first_turn=0, irreversible={"send_email"})
    sent = []
    live = guest.exec_rpc(CODE, tools=tools(sent), effects=main)
    assert live["reason"] == "exited" and live["result"] == b"queued:to=user@example.test;42"
    ledger.flush()
    # Only the irreversible tool is recorded: one intent and one outcome.
    assert (ledger.size, ledger.in_doubt(), sent) == (2, [], [b"to=user@example.test;42"])

    # Rewind: the tape answers and neither the tool nor the ledger is reached.
    assert guest.exec_rpc(CODE, replay=live["tape"], effects=main) == live
    # A live re-run of the same agent, branch and turn is refused before the tool runs.
    again = guest.exec_rpc(CODE, tools=tools(sent), effects=main)
    assert again["reason"] == "effect already recorded" and again["result"] is None
    assert (ledger.size, len(sent)) == (2, 1)

    # A fork is a different branch and records its own effect.
    fork = ledger.scope(branch="fork-1", first_turn=0, irreversible={"send_email"})
    assert guest.exec_rpc(CODE, tools=tools(sent), effects=fork)["reason"] == "exited"
    ledger.flush()
    assert (ledger.size, len(sent)) == (4, 2)
    audit = EffectLedger.verify(path)
    assert audit["size"] == 4 and audit["torn_bytes"] == 0


def test_launch_without_a_ledger_is_unchanged(guest):
    sent = []
    plain = guest.exec_rpc(CODE, tools=tools(sent))
    assert plain["reason"] == "exited" and len(sent) == 1
    with pytest.raises(ValueError):
        guest.exec_rpc(CODE, tools=tools(sent), effects=object())


CHILD = """
import os, signal, sys
from wasmer_rl import EffectLedger, WorldConfig
package, path, mode = open(sys.argv[1], "rb").read(), sys.argv[2], sys.argv[3]
ledger = EffectLedger(path, agent="agent-7")
scope = ledger.scope(branch="main", first_turn=0, irreversible={"send_email"})
def send(request):
    if mode == "during":
        os.kill(os.getpid(), signal.SIGKILL)  # the provider ran; no outcome was written
    return b"ok"
with WorldConfig(timeout_ms=45000).sandbox([package]) as guest:
    report = guest.exec_rpc(sys.argv[4], tools={"lookup": lambda _: b"42", "send_email": send}, effects=scope)
    print(report["reason"], flush=True)
    os.kill(os.getpid(), signal.SIGKILL)
"""


@pytest.mark.parametrize("mode", ["during", "after"])
def test_a_killed_host_process_never_repeats_the_effect(guest, tmp_path, mode):
    path = tmp_path / "effects.wlkl"
    child = subprocess.run(
        [sys.executable, "-I", "-c", textwrap.dedent(CHILD), str(PYTHON), str(path), mode, CODE],
        capture_output=True,
        timeout=120,
    )
    assert child.returncode == -9, child.stderr
    ledger = EffectLedger(path, agent="agent-7")
    # The intent was durable before the tool ran. A kill before the outcome's flush
    # leaves the effect in doubt; it is never reported as not having happened.
    assert ledger.size in (1, 2)
    if mode == "during":
        assert (ledger.size, ledger.in_doubt()) == (1, [0])
    sent = []
    scope = ledger.scope(branch="main", first_turn=0, irreversible={"send_email"})
    again = guest.exec_rpc(CODE, tools=tools(sent), effects=scope)
    assert again["reason"] == "effect already recorded" and sent == []
