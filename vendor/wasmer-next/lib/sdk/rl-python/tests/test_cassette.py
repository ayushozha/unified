"""A restarted agent receives recorded HTTP replies and never repeats a completed call."""

import json
import os
import signal
import subprocess
import sys
import threading
from pathlib import Path

import pytest
from cassette_agent import FIXTURES, attempt, sandbox
from idempotent_service import provider
from wasmer_rl.cassette import (
    CassetteError,
    HttpCassette,
    HttpOperation,
    OutcomeUnknown,
    call_key,
)
from wasmer_rl.monty import PACKAGE

AGENT = Path(__file__).with_name("cassette_agent.py")


@pytest.fixture
def peer():
    with provider() as server:
        yield server


def body(i):
    return json.dumps({"order": i}).encode()


class Interrupted(Exception):
    pass


class CrashAfterSend:
    """Sends for real, then fails before the reply is journaled, like a host crash."""

    def __init__(self, operation):
        self.operation = operation
        self.keyed = operation.keyed

    def send(self, request, key):
        self.operation.send(request, key)
        raise Interrupted


def test_reopen_returns_recorded_replies_without_requests(tmp_path, peer):
    path = tmp_path / "journal"
    op = HttpOperation(peer.url)
    with HttpCassette(path, b"agent") as cassette:
        tools = cassette.tools({"charge": op})
        first = [tools["charge"](body(i)) for i in range(3)]
    assert [json.loads(r[3:])["effect"] for r in first] == [1, 2, 3]
    with HttpCassette(path, b"agent") as cassette:
        assert len(cassette) == 3
        tools = cassette.tools({"charge": op})
        again = [tools["charge"](body(i)) for i in range(5)]
    assert again[:3] == first
    stats = peer.stats()
    assert stats["requests"] == 5 and stats["effects"] == 5 and stats["duplicate_requests"] == 0


def test_key_is_stable_and_sent_to_provider(tmp_path, peer):
    with HttpCassette(tmp_path / "j", b"agent") as cassette:
        cassette.tools({"charge": HttpOperation(peer.url)})["charge"](b"x")
    assert peer.requests[0][1] == call_key(b"agent", 0, b"charge", b"x").hex()
    assert call_key(b"agent", 1, b"charge", b"x") != call_key(b"agent", 0, b"charge", b"x")
    assert call_key(b"a", 0, b"bc", b"") != call_key(b"ab", 0, b"c", b"")
    with pytest.raises(TypeError):
        call_key("agent", 0, b"charge", b"x")
    with pytest.raises(ValueError):
        call_key(b"agent", -1, b"charge", b"x")


def test_divergent_call_is_refused_without_sending(tmp_path, peer):
    path = tmp_path / "j"
    with HttpCassette(path, b"agent") as cassette:
        cassette.tools({"charge": HttpOperation(peer.url)})["charge"](body(0))
    with HttpCassette(path, b"agent") as cassette:
        tools = cassette.tools({"charge": HttpOperation(peer.url)})
        with pytest.raises(CassetteError):
            tools["charge"](body(9))
    assert peer.stats()["requests"] == 1


def test_interrupted_keyed_call_is_resent_with_same_key(tmp_path, peer):
    path = tmp_path / "j"
    op = HttpOperation(peer.url)
    with HttpCassette(path, b"agent") as cassette:
        with pytest.raises(Interrupted):
            cassette.tools({"charge": CrashAfterSend(op)})["charge"](body(0))
        assert cassette.pending() == [] and len(cassette) == 0
    with HttpCassette(path, b"agent") as cassette:
        reply = cassette.tools({"charge": op})["charge"](body(0))
    stats = peer.stats()
    assert json.loads(reply[3:])["effect"] == 1
    assert stats["requests"] == 2 and stats["effects"] == 1 and peer.requests[0][1] == peer.requests[1][1]


def test_interrupted_unkeyed_call_needs_host_resolution(tmp_path, peer):
    path = tmp_path / "j"
    op = HttpOperation(peer.url, key_header=None)
    with HttpCassette(path, b"agent") as cassette, pytest.raises(Interrupted):
        cassette.tools({"charge": CrashAfterSend(op)})["charge"](body(0))
    with HttpCassette(path, b"agent") as cassette:
        assert cassette.pending() == [0]
        tools = cassette.tools({"charge": op})
        with pytest.raises(OutcomeUnknown):
            tools["charge"](body(0))
        assert peer.stats()["requests"] == 1 and peer.requests[0][1] is None
        with pytest.raises(CassetteError):
            cassette.resolve(1, b"200{}")
        cassette.resolve(0, b"200verified")
        assert cassette.pending() == []
        assert cassette.tools({"charge": op})["charge"](body(0)) == b"200verified"
        with pytest.raises(CassetteError):
            cassette.resolve(0, b"200again")
    assert peer.stats()["requests"] == 1


def test_torn_tail_is_dropped_and_other_damage_refused(tmp_path, peer):
    path = tmp_path / "j"
    with HttpCassette(path, b"agent") as cassette:
        tools = cassette.tools({"charge": HttpOperation(peer.url)})
        tools["charge"](body(0))
        tools["charge"](body(1))
    whole = path.read_bytes()
    for cut in (1, 20, 40):
        path.write_bytes(whole[:-cut])
        with HttpCassette(path, b"agent") as cassette:
            assert len(cassette) == 1
        assert path.stat().st_size < len(whole) - cut + 1
    damaged = bytearray(whole)
    damaged[len(whole) // 2] ^= 1
    for data in (bytes(damaged), whole[:8] + b"\xff" * 40 + whole[48:]):
        path.write_bytes(data)
        with pytest.raises(CassetteError):
            HttpCassette(path, b"agent")
    path.write_bytes(whole)
    with pytest.raises(CassetteError):
        HttpCassette(path, b"other agent")


def test_one_process_owns_a_journal(tmp_path):
    path = tmp_path / "j"
    with HttpCassette(path, b"agent"), pytest.raises(CassetteError):
        HttpCassette(path, b"agent")
    HttpCassette(path, b"agent").close()
    assert oct(path.stat().st_mode & 0o777) == "0o600"


def test_standby_takes_over_when_the_owner_closes(tmp_path, peer):
    path = tmp_path / "j"
    owner = HttpCassette(path, b"agent")
    owner.tools({"charge": HttpOperation(peer.url)})["charge"](body(0))
    taken = []
    standby = threading.Thread(target=lambda: taken.append(HttpCassette(path, b"agent", wait=True)))
    standby.start()
    standby.join(0.3)
    assert standby.is_alive() and not taken
    owner.close()
    standby.join(10)
    with taken[0] as cassette:
        assert len(cassette) == 1
        assert cassette.tools({"charge": HttpOperation(peer.url)})["charge"](body(0))[:3] == b"200"
    assert peer.stats()["requests"] == 1


def test_standby_guest_resumes_after_owner_is_killed(tmp_path, peer):
    path = tmp_path / "j"
    env = {**os.environ, "WASMER_TEST_FILES": str(FIXTURES)}
    command = [sys.executable, str(AGENT), str(path), peer.url, "5", "s"]
    primary = subprocess.Popen(command, stdout=subprocess.PIPE, env=env)
    held = threading.Event()
    release = threading.Event()

    def hold(index, when):
        if index == 3 and when == "before":
            held.set()
            release.wait(120)
            os.kill(primary.pid, signal.SIGKILL)

    peer.hook = hold
    assert held.wait(120)
    spare = subprocess.Popen([*command, "standby"], stdout=subprocess.PIPE, env=env)
    assert spare.stdout.readline() == b"ready\n"
    release.set()
    primary.wait(120)
    out, _ = spare.communicate(timeout=120)
    assert primary.returncode == -signal.SIGKILL and spare.returncode == 0
    assert json.loads(out) == [1, 2, 3, 4, 5]
    assert peer.stats()["duplicate_effects"] == 0


@pytest.mark.parametrize(
    "url, options",
    [
        ("http://example.com/x", {}),
        ("ftp://127.0.0.1/x", {}),
        ("https://user@example.com/x", {}),
        ("https://example.com/x#frag", {}),
        ("https://example.com:0/x", {}),
        ("http://127.0.0.1/x", {"method": "TRACE"}),
        ("http://127.0.0.1/x", {"kind": "basic"}),
        ("http://127.0.0.1/x", {"credential": "token"}),
        ("http://127.0.0.1/x", {"key_header": ""}),
        ("http://127.0.0.1/x", {"timeout": 0}),
    ],
)
def test_operation_rejects_unsafe_settings(url, options):
    with pytest.raises(ValueError):
        HttpOperation(url, **options)


def test_operation_limits_and_reflection(tmp_path, peer):
    op = HttpOperation(peer.url, credential=lambda: "synthetic-token-1")
    with pytest.raises(ValueError):
        op.send(b"x" * 65537, "k")
    with pytest.raises(ValueError):
        op.send("text", "k")
    # The provider echoes the body, so a guest cannot extract the credential through it.
    assert op.send(b"plain", "k")[:3] == b"200"
    echo = HttpOperation(peer.url, credential=lambda: "plain")
    with pytest.raises(ValueError):
        echo.send(b"plain", "k2")
    with HttpCassette(tmp_path / "j", b"agent") as cassette:
        tools = cassette.tools({"charge": op})
        with pytest.raises(ValueError):
            tools["charge"]("not bytes")
        with pytest.raises(TypeError):
            cassette.tools({})
        with pytest.raises(ValueError):
            cassette.tools({"charge": op}, first_turn=-1)


def test_guest_replays_prefix_then_continues(tmp_path, peer):
    path = tmp_path / "j"
    assert attempt(path, peer.url, 3, "a") == [1, 2, 3]
    assert attempt(path, peer.url, 3, "a") == [1, 2, 3]
    assert peer.stats()["requests"] == 3
    assert attempt(path, peer.url, 6, "a") == [1, 2, 3, 4, 5, 6]
    stats = peer.stats()
    assert stats["requests"] == 6 and stats["duplicate_effects"] == 0


def test_guest_sees_generic_error_on_divergence(tmp_path, peer):
    path = tmp_path / "j"
    attempt(path, peer.url, 1, "a")
    with HttpCassette(path, b"a") as cassette, sandbox(["charge"]) as world:
        tools = cassette.tools({"charge": HttpOperation(peer.url)})
        report = world.exec_rpc("result=external_lookup('charge', b'changed')", tools=tools)
    assert report["result"] is None and b"changed" not in report["stderr"]
    assert peer.stats()["requests"] == 1


@pytest.mark.parametrize("phase", ["before", "after"])
def test_killed_host_recovers_without_duplicate_effects(tmp_path, peer, phase):
    """SIGKILL the host process while the provider handles call 3, then restart it."""
    path = tmp_path / "j"
    command = [sys.executable, str(AGENT), str(path), peer.url, "5", "k"]
    env = {**os.environ, "WASMER_TEST_FILES": str(FIXTURES)}
    child = subprocess.Popen(command, stdout=subprocess.PIPE, env=env)

    def kill(index, when):
        if index == 3 and when == phase:
            os.kill(child.pid, signal.SIGKILL)

    peer.hook = kill
    out, _ = child.communicate(timeout=120)
    assert child.returncode == -signal.SIGKILL and out == b""
    peer.hook = None
    done = subprocess.run(command, stdout=subprocess.PIPE, env=env, timeout=120, check=True)
    assert json.loads(done.stdout) == [1, 2, 3, 4, 5]
    stats = peer.stats()
    assert stats["effects"] == 5 and stats["duplicate_effects"] == 0
    assert stats["duplicate_requests"] <= 1


def test_fixture_is_pinned():
    assert (FIXTURES / PACKAGE).is_file()
