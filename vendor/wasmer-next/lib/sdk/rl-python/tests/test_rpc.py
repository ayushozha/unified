"""Exercise real WASIX Python guests, including refusal and recovery paths."""

import hashlib
import json
import os
from pathlib import Path

import pytest
from wasmer_rl import WorldConfig

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
PYTHON = ROOT / "examples/python--python@3.13.5.webc"
CALL = "result = external_lookup('echo', b'private-request')"


@pytest.fixture(scope="module")
def package():
    raw = PYTHON.read_bytes()
    assert (
        hashlib.sha256(raw).hexdigest() == "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
    )
    return raw


@pytest.fixture(scope="module")
def guest(package):
    with WorldConfig(timeout_ms=45000).sandbox([package]) as sandbox:
        yield sandbox


def test_binary_replay_separate_from_logs(guest):
    seen = []

    def echo(value):
        seen.append(value)
        return value[::-1]

    code = """print('guest log')
x = external_lookup('α', bytes(range(256)))
result = external_lookup('α', x)
"""
    live = guest.exec_rpc(code, tools={"α": echo})
    expected = bytes(range(256))
    assert live["result"] == expected and live["code"] == 0 and live["reason"] == "exited"
    assert live["stderr"] == b"guest log\n" and not live["stderr_truncated"]
    assert guest.exec_rpc(code, replay=live["tape"]) == live
    assert guest.exec_rpc(code, replay=live["tape"]) == live
    assert seen == [expected, expected[::-1]]


def test_replay_checks_requests_and_end(guest):
    tape = guest.exec_rpc(CALL, tools={"echo": lambda _: b"ok"})["tape"]
    assert b"private-request" not in tape
    for program in (
        CALL.replace("echo", "other"),
        CALL.replace("private-request", "modified"),
        CALL + "\n" + CALL,
    ):
        changed = guest.exec_rpc(program, replay=tape)
        assert changed["reason"] == "replay mismatch" and changed["result"] is None
    skipped = guest.exec_rpc("result=b'fiction'", replay=tape)
    assert skipped["reason"] == "unused recorded calls" and skipped["result"] is None
    with pytest.raises(ValueError, match="recording"):
        guest.exec_rpc(CALL, replay=tape[:-1])
    with pytest.raises(ValueError, match="replay"):
        guest.exec_rpc(CALL, tools={}, replay=tape)


def test_missing_errors_and_invalid_host_returns(guest):
    def unavailable(_):
        raise RuntimeError("private sentinel")

    code = """result=b''
for name in ['absent','unavailable','wrong','large']:
    try:
        external_lookup(name)
    except (NameError,RuntimeError) as exc:
        result += type(exc).__name__.encode() + b':' + str(exc).encode() + b';'
"""
    live = guest.exec_rpc(
        code, tools={"unavailable": unavailable, "wrong": lambda _: 123, "large": lambda _: bytes(65537)}
    )
    assert live["result"] == b"NameError:absent;" + 3 * b"RuntimeError:tool failed;"
    assert b"private sentinel" not in live["tape"] + live["stderr"]
    assert guest.exec_rpc(code, replay=live["tape"]) == live


def test_failure_does_not_repeat_or_lose_call(guest):
    seen = []

    def echo(data):
        seen.append(data)
        return b"accepted"

    for after, reason in (("\n" + CALL, "call limit"), ("\nraise ValueError('after call')", "guest failed")):
        seen.clear()
        failed = guest.exec_rpc(CALL + after, tools={"echo": echo}, max_calls=1)
        assert failed["reason"] == reason and failed["result"] is None
        assert guest.exec_rpc(CALL, replay=failed["tape"])["result"] == b"accepted"
        assert seen == [b"private-request"]


@pytest.mark.parametrize("binding", [{"": bytes}, {"n\0ame": bytes}, {"α" * 65: bytes}, {"x": 42}])
def test_reject_invalid_bindings(guest, binding):
    with pytest.raises(ValueError, match="binding"):
        guest.exec_rpc(CALL, tools=binding)


def test_invalid_inputs_and_closed(package):
    with WorldConfig().sandbox([package]) as world:
        for code, limit in ((CALL, 65), ("x\0", 1), (" " * 65537, 1)):
            with pytest.raises(ValueError):
                world.exec_rpc(code, max_calls=limit)
        with pytest.raises(OverflowError):
            world.exec_rpc(CALL, max_calls=-1)
    with pytest.raises(RuntimeError, match="closed"):
        world.exec_rpc(CALL)


@pytest.mark.parametrize("policy", [{"commands": ["python"]}, {"stdin": True}])
def test_manifest_requires_both_grants(package, policy):
    manifest = json.dumps({"package_sha256": [hashlib.sha256(package).hexdigest()], **policy})
    with (
        WorldConfig(manifest=manifest).sandbox([package]) as world,
        pytest.raises(PermissionError, match="stdin"),
    ):
        world.exec_rpc(CALL, tools={"echo": bytes})


def test_frame_and_result_limits(guest):
    live = guest.exec_rpc("result=external_lookup('echo',bytes(65536))", tools={"echo": bytes})
    assert live["result"] == bytes(65536)
    extra = guest.exec_rpc("result=bytes(65537)")
    assert extra["result"] is None and extra["reason"] == "frame limit"
    bad = guest.exec_rpc("import sys;sys.__stdout__.buffer.write(bytes(4));result=b''")
    assert bad["result"] is None and bad["reason"] == "invalid frame size"
    assert guest.exec_rpc("result=b''", max_calls=0)["result"] == b""


def test_smaller_output_limit(package):
    with WorldConfig(timeout_ms=45000, output_bytes=3).sandbox([package]) as world:
        seen = []
        request = world.exec_rpc(CALL, tools={"echo": seen.append})
        assert request["reason"] == "frame limit" and request["result"] is None and not seen
        result = world.exec_rpc("print('long');result=external_lookup('foo',b'xyz')", tools={"foo": bytes})
        assert result["result"] == b"xyz" and result["stderr"] == b"lon" and result["stderr_truncated"]


def test_guest_deadline_and_recovery(package):
    with WorldConfig(timeout_ms=4000).sandbox([package]) as world:
        result = world.exec_rpc("import time; time.sleep(30); result=b'unexpected'")
        assert result["reason"] == "timeout" and result["result"] is None
        assert world.exec_rpc("result = b'next'")["result"] == b"next"


def test_callback_can_use_an_independent_world(guest, package):
    with WorldConfig(timeout_ms=45000).sandbox([package]) as other:

        def tool(data):
            return other.exec_code(
                "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read()[::-1])", stdin=data
            )["stdout"]

        live = guest.exec_rpc(CALL, tools={"echo": tool})
        assert live["result"] == b"tseuqer-etavirp" and live["reason"] == "exited"


def test_replay_cannot_increase_the_world_limit(guest, package):
    program = "result=external_lookup('data')"
    live = guest.exec_rpc(program, tools={"data": lambda _: b"long"})
    assert live["result"] == b"long"
    with WorldConfig(timeout_ms=45000, output_bytes=3).sandbox([package]) as world:
        reply = world.exec_rpc(program, replay=live["tape"])
        assert reply["result"] is None and reply["reason"] == "invalid replay result"
