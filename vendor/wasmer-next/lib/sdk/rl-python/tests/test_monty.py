"""Run the same lookup contract against Pydantic Monty and offline WASIX Python."""

from concurrent.futures import ThreadPoolExecutor
from threading import get_ident

import pytest
from wasmer_rl.monty import Monty, MontyRuntimeError


@pytest.fixture(params=["upstream", "wasix"])
def engine(request):
    return (
        pytest.importorskip("pydantic_monty")
        if request.param == "upstream"
        else pytest.importorskip("wasmer_rl.monty")
    )


def test_multiple_feeds_and_lazy_bindings(engine):
    calls = []
    events = []
    owner = get_ident()

    def add(left, right):
        calls.append((get_ident(), left, right))
        return left + right

    with engine.Monty() as pool, pool.checkout() as session:
        tools = {"n": 99, "plus": add, "unused": object(), "delta": 4}
        result = session.feed_run(
            "a=plus(n,right=delta)\nprint(a)\na",
            inputs={"n": 2},
            external_lookup=tools,
            print_callback=lambda stream, text: events.append((stream, text)),
        )
        assert result == 6
        assert session.feed_run("a+n+delta") == 12
        assert session.feed_run("def twice(value):\n    return 2*plus(value,1)") is None
        assert session.feed_run("twice(6)", external_lookup=tools) == 14
        with pytest.raises(engine.MontyRuntimeError, match="NameError"):
            session.feed_run("plus(1,2)")
        assert session.feed_run("a") == 6
    assert events == [("stdout", "6\n")]
    assert calls == [(owner, 2, 4), (owner, 6, 1)]


def test_logs_even_on_failure_and_syntax_recovery(engine):
    events = []

    def collect(stream, text):
        events.append((stream, text))

    with engine.Monty() as pool, pool.checkout() as s:
        assert s.feed_run("print(1);print(2)", print_callback=collect) is None
        with pytest.raises(engine.MontyRuntimeError, match="ZeroDivisionError"):
            s.feed_run("import sys\nprint('err',file=sys.stderr)\n1/0", print_callback=collect)
        with pytest.raises(engine.MontySyntaxError):
            s.feed_run("broken!!!")
        assert s.feed_run("40+2") == 42
    assert events == [("stdout", "1\n2\n"), ("stderr", "err\n")]


def test_independent_checkouts(engine):
    with engine.Monty() as pool:
        with pool.checkout() as a:
            assert a.feed_run("name='first'") is None
        with pool.checkout() as b, pytest.raises(engine.MontyRuntimeError, match="NameError"):
            b.feed_run("name")


def test_nested_json_reply_and_input(engine):
    def scale(rows, *, factor):
        return {"result": [x * factor for x in rows], "ok": True, "reason": None}

    with engine.Monty() as pool, pool.checkout() as session:
        result = session.feed_run(
            "scale(rows,factor=3)", inputs={"rows": [1, 2, 5]}, external_lookup={"scale": scale}
        )
        assert result == {"result": [3, 6, 15], "ok": True, "reason": None}


def test_call_failures_and_unserializable_host_reply():
    def failed():
        raise ValueError("host-only secret")

    with Monty() as pool, pool.checkout() as session:
        for func in (failed, object, lambda: float("inf"), lambda: "z" * 65537):
            with pytest.raises(MontyRuntimeError, match="external call failed") as info:
                session.feed_run("fn()", external_lookup={"fn": func})
            assert "host-only secret" not in str(info.value)
        assert session.feed_run("1") == 1
    assert session.tape and b"host-only secret" not in session.tape


def test_session_reuse_and_thread_ownership():
    with Monty() as pool, pool.checkout() as session:

        def nested():
            with pytest.raises(RuntimeError, match="busy"):
                session.feed_run("2")
            return "handled"

        assert session.feed_run("nested()", external_lookup={"nested": nested}) == "handled"
        with ThreadPoolExecutor(max_workers=1) as executor, pytest.raises(RuntimeError, match="owned"):
            executor.submit(session.feed_run, "1").result(timeout=3)
        assert session.feed_run("42") == 42
    with pytest.raises(RuntimeError, match="closed"):
        session.feed_run("1")
    with pytest.raises(RuntimeError, match="closed"), pool.checkout():
        pass


def test_validation_and_recovery():
    with Monty() as pool, pool.checkout() as s:
        for inputs in ({"not-valid": 1}, {"x": float("nan")}, {"x": "a" * 65536}):
            with pytest.raises(ValueError):
                s.feed_run("pass", inputs=inputs)
        with pytest.raises(TypeError):
            s.feed_run("x", inputs={"x": object()})
        with pytest.raises(MontyRuntimeError, match="limit"):
            s.feed_run("print('x'*70000)")
        with pytest.raises(MontyRuntimeError, match="limit"):
            s.feed_run("'z'*65537")
        assert s.feed_run("6*7") == 42


@pytest.mark.parametrize("deadline", [0, True, 3601, float("nan"), float("inf")])
def test_deadline(deadline):
    with pytest.raises(ValueError, match="deadline"):
        Monty(request_timeout=deadline)


def test_rejects_other_package():
    with pytest.raises(ValueError, match="package"):
        Monty(package=b"other")


def test_timeout_and_clean_new_session():
    with Monty(request_timeout=5) as pool:
        with pool.checkout() as session, pytest.raises(TimeoutError):
            session.feed_run("import time; time.sleep(30)")
        with pool.checkout() as fresh:
            assert fresh.feed_run("1+1") == 2


def test_alias_cannot_reuse_a_revoked_handler():
    seen = []
    with Monty() as pool, pool.checkout() as session:
        session.feed_run("saved = record", external_lookup={"record": seen.append})
        with pytest.raises(MontyRuntimeError, match="external call failed"):
            session.feed_run("saved(8)")
        assert session.feed_run("saved(9)", external_lookup={"record": seen.append}) is None
    assert seen == [9]


def test_exchange_limit_stops_session_without_implicit_retry():
    with Monty() as pool, pool.checkout() as session:
        for i in range(63):
            assert session.feed_run("x", inputs={"x": i}) == i
        with pytest.raises(MontyRuntimeError, match="call limit"):
            session.feed_run("42")
        with pytest.raises(RuntimeError, match="closed"):
            session.feed_run("42")
