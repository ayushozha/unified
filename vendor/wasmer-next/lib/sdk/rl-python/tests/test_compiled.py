"""A compiled feed must still be an isolated, bounded Python session."""

import operator
from concurrent.futures import ThreadPoolExecutor
from threading import get_ident

import pytest

from wasmer_rl import RpcCancellation
from wasmer_rl import monty


@pytest.fixture
def fast():
    from wasmer_rl.compiled import Monty

    return Monty


def test_lazy_numeric_scope_does_not_need_a_python_package(fast, monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    with fast() as pool, pool.checkout() as s:
        assert s.feed_run("v=3\nv*v") == 9
        assert s.feed_run("v+=n\nv", inputs={"n": 4}) == 7
        assert s.feed_run("v+n") == 11
        assert s.backend == "wasm"
        with pool.checkout() as t:
            assert t.feed_run("v=99\nv") == 99
        assert s.feed_run("v") == 7
    with pytest.raises(RuntimeError, match="closed"):
        s.feed_run("v")
    assert s.tape


def test_one_template_different_inputs_and_isolation(fast):
    code = "total=seed\nfor i in range(lo,hi,2):\n    total += i*i % mod\ntotal"
    with fast() as pool:

        def run(seed):
            with pool.checkout() as s:
                lo, hi, mod = seed - 30, seed + 90, seed + 3
                assert s.feed_run(code, inputs=dict(seed=seed, lo=lo, hi=hi, mod=mod)) == seed + sum(
                    i * i % mod for i in range(lo, hi, 2)
                )
                assert s.feed_run("i") == hi - 2
                assert s.backend == "wasm"

        run(1)
        with ThreadPoolExecutor(4) as executor:
            list(executor.map(run, range(40)))


def test_nested_ranges_loop_targets_and_missing_names(fast):
    with fast() as pool, pool.checkout() as s:
        code = "out = 0\nfor i in range(12, 0, -3):\n    for j in range(3):\n        out += i * j\n        j = 44\nout"
        assert s.feed_run(code) == 90
        assert s.feed_run("i+j") == 47
        assert s.backend == "wasm"
        assert s.feed_run("for i in range(0):\n    j = 0\ni+j") == 47
        assert s.backend == "wasix"
        with pytest.raises(monty.MontyRuntimeError, match="NameError"):
            s.feed_run("missing")


def test_signed_arithmetic_and_intermediate_overflow(fast):
    values = [-101, -7, -1, 0, 1, 3, 25]
    with fast() as pool:
        for op, fn in (
            ("%", operator.mod),
            ("//", operator.floordiv),
            ("*", operator.mul),
            ("+", operator.add),
            ("-", operator.sub),
        ):
            with pool.checkout() as s:
                for a in values:
                    for b in values:
                        if b == 0:
                            continue
                        assert s.feed_run("a" + op + "b", inputs={"a": a, "b": b}) == fn(a, b)
                assert s.backend == "wasm"
        with pool.checkout() as s:
            assert s.feed_run("n*n//n", inputs={"n": 1 << 46}) == 1 << 46
            assert s.backend == "wasix"
            assert s.feed_run("n") == 1 << 46


def test_checked_error_keeps_python_progress(fast):
    with fast() as pool, pool.checkout() as s:
        assert s.feed_run("n=11\nn") == 11
        with pytest.raises(monty.MontyRuntimeError, match="ZeroDivisionError"):
            s.feed_run("n+=3\nb=5%0")
        assert s.feed_run("n") == 14
        assert s.backend == "wasix"
        with pytest.raises(monty.MontySyntaxError):
            s.feed_run("x = ??")
        assert s.feed_run("sum([n, 1])") == 15


def test_terminal_tools_always_use_current_grant(fast):
    calls = []
    owner = get_ident()
    with fast() as pool, pool.checkout() as s:

        def add(n, *, by):
            with pytest.raises(RuntimeError, match="busy"):
                s.feed_run("0")
            calls.append((get_ident(), n, by))
            return n + by

        src = "a=advance(a, by=n)\na"
        assert s.feed_run(src, inputs={"a": 3, "n": 2}, external_lookup={"advance": add}) == 5
        assert s.feed_run(src, external_lookup={"advance": add}) == 7
        assert s.feed_run("advance(a, by=3)", external_lookup={"advance": add}) == 10
        assert s.backend == "wasm"
        with pytest.raises(monty.MontyRuntimeError, match="NameError"):
            s.feed_run(src)
        assert s.feed_run("a") == 7
    assert calls == [(owner, 3, 2), (owner, 5, 2), (owner, 7, 3)]


def test_failed_callback_never_retries_or_leaks(fast):
    done = []

    def broken(n):
        done.append(n)
        raise RuntimeError("private detail")

    with fast() as pool, pool.checkout() as s:
        with pytest.raises(monty.MontyRuntimeError, match="external call failed") as info:
            s.feed_run("v=4\nf(v)", external_lookup={"f": broken})
        assert "private" not in str(info.value)
        assert s.backend == "wasm" and s.feed_run("v") == 4
        assert s.feed_run("v.bit_length()") == 3
        assert s.backend == "wasix"
    assert done == [4]


def test_thread_grants_shadowing_and_close(fast):
    with fast() as pool, pool.checkout() as s:
        with ThreadPoolExecutor(1) as executor, pytest.raises(RuntimeError, match="owned"):
            executor.submit(s.feed_run, "1").result(timeout=2)
        called = []
        assert s.feed_run("x=77\nx") == 77
        with pytest.raises(monty.MontyRuntimeError, match="TypeError"):
            s.feed_run("x(4)", external_lookup={"x": called.append})
        assert called == []
        assert s.backend == "wasix"
    with pytest.raises(RuntimeError, match="closed"), pool.checkout():
        pass


def test_cancellation_and_budget(fast):
    cancel = RpcCancellation()
    with fast() as pool, pool.checkout(cancel=cancel) as s:
        cancel.cancel()
        with pytest.raises(RuntimeError, match="cancelled"):
            s.feed_run("1+2")
    with fast() as pool, pool.checkout() as s:
        for _ in range(63):
            assert s.feed_run("2-1") == 1
        with pytest.raises(monty.MontyRuntimeError, match="limit"):
            s.feed_run("3")
    with pytest.raises(ValueError, match="deadline"):
        fast(request_timeout=0)
    with pytest.raises(ValueError, match="package"):
        fast(package=b"invalid")
