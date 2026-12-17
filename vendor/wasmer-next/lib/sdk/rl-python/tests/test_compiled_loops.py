"""Ordered host callbacks from independent integer loops."""

import pytest
from wasmer_rl import RpcCancellation
from wasmer_rl.compiled import Monty
from wasmer_rl.monty import MAX_MESSAGE, MontyRuntimeError

CODE = "for i in range(1000):\n    ext_function(i)\n"


def test_full_callback_loop_never_enters_python_guest(monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    calls = []
    with Monty(exchanges=1024) as pool, pool.checkout() as s:
        assert s.feed_run(CODE, external_lookup={"ext_function": calls.append}) is None
        assert s.backend == "wasm"
        assert s.feed_run("i") == 999
    assert calls == list(range(1000))
    assert sum(entry[0] == "lookup" for entry in s.tape[0]) == 1000


def test_limit_denies_whole_batch_and_default_stays_bounded():
    calls = []
    with Monty() as pool, pool.checkout() as s:
        with pytest.raises(MontyRuntimeError, match="limit"):
            s.feed_run(CODE, external_lookup={"ext_function": calls.append})
        with pytest.raises(RuntimeError, match="closed"):
            s.feed_run("3")
    assert calls == []


@pytest.mark.parametrize("n", [0, -1, 1.5, 100_000, True])
def test_invalid_budget(n):
    with pytest.raises(ValueError, match="exchange"):
        Monty(exchanges=n)


def test_keyword_arguments_dynamic_bounds_and_descending_order():
    calls = []

    def collect(x, *, delta):
        calls.append((x, delta))
        return {"from": x}

    with Monty() as pool, pool.checkout() as s:
        source = "for j in range(hi, lo, -3):\n    add(j*2,delta=j%5+offset)"
        assert (
            s.feed_run(source, inputs={"hi": 14, "lo": -8, "offset": 13}, external_lookup={"add": collect})
            is None
        )
        assert s.feed_run("j") == -7
        assert s.backend == "wasm"
    assert calls == [(j * 2, j % 5 + 13) for j in range(14, -8, -3)]


def test_exception_never_restarts_a_stream_and_state_stops_at_failed_call():
    calls = []

    def fail(k):
        calls.append(k)
        if k == 17:
            raise ValueError("private failure")

    with Monty(exchanges=1024) as pool, pool.checkout() as s:
        with pytest.raises(MontyRuntimeError, match="external call failed") as info:
            s.feed_run(CODE, external_lookup={"ext_function": fail})
        assert "private failure" not in str(info.value)
        assert s.feed_run("i") == 17
        assert s.backend == "wasm"
    assert calls == list(range(18))


def test_exact_credit_and_rebind_grant():
    a, b = [], []
    with Monty(exchanges=8) as pool, pool.checkout() as s:
        source = "for i in range(3):\n    log(i)"
        for target in (a, b):
            s.feed_run(source, external_lookup={"log": target.append})
        assert a == b == [0, 1, 2]
        with pytest.raises(MontyRuntimeError, match="limit"):
            s.feed_run(source, external_lookup={"log": a.append})
        assert a == [0, 1, 2]


def test_cancellation_stops_between_calls():
    cancel = RpcCancellation()
    done = []

    def stop(i):
        done.append(i)
        if i == 12:
            cancel.cancel()

    with (
        Monty(exchanges=1024) as pool,
        pool.checkout(cancel=cancel) as s,
        pytest.raises(RuntimeError, match="cancelled"),
    ):
        s.feed_run(CODE, external_lookup={"ext_function": stop})
    assert done == list(range(13))


def test_bad_reply_never_retries():
    done = []

    def huge(k):
        done.append(k)
        return "x" * MAX_MESSAGE

    with Monty() as pool, pool.checkout() as s:
        with pytest.raises(MontyRuntimeError, match="external call failed"):
            s.feed_run("for i in range(5):\n    log(i)", external_lookup={"log": huge})
        assert s.backend == "wasm"
    assert done == [0]


def test_trace_memory_bounded_independently_of_requests():
    seen = []

    def send(k):
        seen.append(k)
        return "x" * (MAX_MESSAGE - 5)

    with (
        Monty(exchanges=200) as pool,
        pool.checkout() as s,
        pytest.raises(MontyRuntimeError, match="recording limit"),
    ):
        s.feed_run("for i in range(180):\n    log(i)", external_lookup={"log": send})
    assert 0 < len(seen) < 70 and seen == list(range(len(seen)))


def test_zero_trip_does_not_bind_the_target_or_call():
    calls = []
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run("i=9\ni") == 9
        assert s.feed_run("for i in range(5,1):\n    zero(i)", external_lookup={"zero": calls.append}) is None
        assert calls == [] and s.feed_run("i") == 9


def test_result_dependent_program_runs_only_once_in_wasix():
    seen = []

    def answer(k):
        seen.append(k)
        return k + 3

    with Monty(exchanges=200) as pool, pool.checkout() as s:
        assert (
            s.feed_run("v=0\nfor i in range(3):\n    v+=answer(i)\nv", external_lookup={"answer": answer})
            == 12
        )
        assert s.backend == "wasix"
    assert seen == [0, 1, 2]


def test_mutating_caller_bindings_does_not_swap_a_grant_mid_loop():
    bindings, seen = {}, []

    def append(x):
        seen.append(x)
        bindings["tool"] = lambda _: pytest.fail("unexpected grant")

    bindings["tool"] = append
    with Monty() as pool, pool.checkout() as session:
        session.feed_run("for x in range(4):\n    tool(x)", external_lookup=bindings)
    assert seen == list(range(4))


def test_maximum_limit_includes_request_and_refuses_overflow_without_side_effects():
    from wasmer_rl._numeric import MAX_EXCHANGES

    seen = []
    with Monty(exchanges=MAX_EXCHANGES) as pool:
        for n in (MAX_EXCHANGES, MAX_EXCHANGES + 1, 1 << 60):
            with pool.checkout() as session, pytest.raises(MontyRuntimeError, match="limit"):
                session.feed_run(
                    "for k in range(n):\n    tool(k)", inputs={"n": n}, external_lookup={"tool": seen.append}
                )
            assert seen == []
        with pool.checkout() as session:
            session.feed_run(
                "for k in range(n):\n    tool(k)",
                inputs={"n": MAX_EXCHANGES - 1},
                external_lookup={"tool": seen.append},
            )
        assert seen == list(range(MAX_EXCHANGES - 1))


def test_shadowing_the_iterator_or_call_denies_the_prepared_plan():
    from wasmer_rl._numeric import Unsupported, lower

    plan = lower(CODE)
    for scope, tools in (
        ({"range": 4}, {"ext_function": int}),
        ({"ext_function": 9}, {"ext_function": int}),
        ({}, {"range": int, "ext_function": int}),
        ({}, {}),
    ):
        with pytest.raises(Unsupported):
            plan.run(scope, tools)
    assert lower("for x in range(3):\n    x(x)") is None
