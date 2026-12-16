"""Stop only a selected guest and keep the reply that preceded cancellation."""

import hashlib
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Event

import pytest
from wasmer_rl import RpcCancellation, WorldConfig
from wasmer_rl.monty import DIGEST, PACKAGE, Monty, MontyRuntimeError

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))


@pytest.fixture(scope="module")
def world():
    package = (ROOT / PACKAGE).read_bytes()
    assert hashlib.sha256(package).hexdigest() == DIGEST
    with WorldConfig(timeout_ms=45000).sandbox([package]) as guest:
        yield guest


def test_precancelled_refuses_dispatch(world):
    seen = []
    stop = RpcCancellation()
    assert not stop.cancelled
    stop.cancel()
    stop.cancel()
    assert stop.cancelled
    with pytest.raises(RuntimeError, match="before launch"):
        world.exec_rpc("result=external_lookup('tool')", tools={"tool": seen.append}, cancel=stop)
    assert not seen


def test_stop_while_waiting_and_recover(world):
    signal = Event()
    stop = RpcCancellation()
    calls = []

    def start(data):
        calls.append(data)
        signal.set()
        return b"ready"

    first = "result=external_lookup('begin', b'once')"
    with ThreadPoolExecutor(max_workers=1) as worker:
        future = worker.submit(
            world.exec_rpc, first + "\nimport time; time.sleep(30)", tools={"begin": start}, cancel=stop
        )
        assert signal.wait(timeout=20)
        stop.cancel()
        outcome = future.result(timeout=8)
    assert outcome["reason"] == "cancelled" and outcome["result"] is None
    replay = world.exec_rpc(first, replay=outcome["tape"], cancel=RpcCancellation())
    assert replay["result"] == b"ready" and calls == [b"once"]
    assert world.exec_rpc("result=b'after'")["result"] == b"after"


def test_stop_in_callback_does_not_start_next(world):
    stop = RpcCancellation()
    seen = []

    def stop_here(data):
        seen.append(data)
        stop.cancel()
        return b"first result"

    code = "result=external_lookup('stop',b'first')"
    outcome = world.exec_rpc(
        code + "\nresult=external_lookup('stop',b'late')", tools={"stop": stop_here}, cancel=stop
    )
    assert seen == [b"first"]
    assert outcome["reason"] == "cancelled" and outcome["result"] is None
    assert world.exec_rpc(code, replay=outcome["tape"])["result"] == b"first result"


def test_idle_listener_has_identical_tape(world):
    code = "result=external_lookup('echo',b'hello')"
    live = world.exec_rpc(code, tools={"echo": bytes})
    assert live["result"] == b"hello"
    assert world.exec_rpc(code, tools={"echo": bytes}, cancel=RpcCancellation()) == live


def test_session_stop_and_independent_guest():
    stop = RpcCancellation()
    with Monty() as pool, pool.checkout(cancel=stop) as first, pool.checkout() as other:
        with pytest.raises(MontyRuntimeError, match="cancelled"):
            first.feed_run("stop()\n42", external_lookup={"stop": stop.cancel})
        assert other.feed_run("6*7") == 42
    assert first.tape
