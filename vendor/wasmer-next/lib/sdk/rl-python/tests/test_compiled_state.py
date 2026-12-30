"""Mutable lists cross feeds as complete values. Each run owns a fresh Wasm page."""

import struct

import pytest
from wasmer_rl import RpcCancellation, _numeric, monty
from wasmer_rl._numeric import I64_MAX, MAX_ITEMS, Unsupported, lower
from wasmer_rl.compiled import Monty


def test_guest_restores_only_the_active_rows_and_sums_their_values():
    seed = lower("points = [amount * units, -credit, 17]\nsum(points)")
    world = seed.program.create()
    assert seed.reads == ("amount", "units", "credit")
    assert world.call("run", 9, 7, 14) == (3, 66)
    with memoryview(world.snapshot()) as view:
        assert struct.unpack_from("<4q", view) == (3, 63, -14, 17)

    update = lower("points.append(delta)\nsum(points)")
    world = update.program.create()
    padding = [I64_MAX] * (MAX_ITEMS - 2)
    assert world.call("run", 8, 2, -9, 20, *padding) == (3, 19)
    with memoryview(world.snapshot()) as view:
        assert struct.unpack_from("<5q", view) == (3, -9, 20, 8, 0)
    with memoryview(update.program.create().snapshot()) as view:
        assert not any(view[:40])
    with pytest.raises(RuntimeError):
        world.call("run", 8, MAX_ITEMS + 1, -9, 20, *padding)


@pytest.mark.parametrize("key", ["daily_returns", "_counter7", "range"])
def test_changed_inputs_and_independent_reductions(key, monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    code = (
        f"prior = sum({key})\n"
        f"{key}.append((sample * scale - prior) // 3)\n"
        f"{key}.append(len({key}) - prior)\n"
        f"after = sum({key})\n"
        f"assert len({key}) == expected\n"
        "after + prior"
    )
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(f"{key} = []\nsum({key})") == 0
        rows = []
        for sample, scale in [(4, -9), (-5, 2), (18, 0), (0, 13), (-32, -3)]:
            prior = sum(rows)
            rows.append((sample * scale - prior) // 3)
            rows.append(len(rows) - prior)
            inputs = {"sample": sample, "scale": scale, "expected": len(rows)}
            assert s.feed_run(code, inputs=inputs) == sum(rows) + prior
            assert s.feed_run(f"len({key}) * sum({key})") == len(rows) * sum(rows)
            assert s.feed_run("after - prior") == sum(rows) - prior
        assert s.backend == "wasm"


def test_cached_programs_have_no_shared_rows_or_returned_aliases():
    seed = "readings = [k, -k, k*k]\nreadings"
    with Monty() as pool:
        with pool.checkout() as left, pool.checkout() as right:
            copy = left.feed_run(seed, inputs={"k": 3})
            copy.clear()
            assert right.feed_run(seed, inputs={"k": 5}) == [5, -5, 25]
            update = "readings.append(sum(readings))\nreadings"
            assert left.feed_run(update) == [3, -3, 9, 9]
            assert right.feed_run(update) == [5, -5, 25, 25]
            assert left.feed_run("readings.append(-1)") is None
            assert left.feed_run("sum(readings)") == 17
            assert right.feed_run("len(readings)") == 4
            assert left.backend == right.backend == "wasm"
        with pool.checkout() as again:
            assert again.feed_run(seed, inputs={"k": 0}) == [0, 0, 0]


def test_exact_shared_capacity_then_move_once_to_wasix():
    assert MAX_ITEMS + 1 + _numeric.MAX_VARS == _numeric.MAX_ARGS
    initial = list(range(MAX_ITEMS - 1))
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(f"queue = {initial}") is None
        assert s.feed_run("queue.append(-3)\nlen(queue)") == MAX_ITEMS
        assert s.backend == "wasm"
        assert s.feed_run("queue.append(-4)\nqueue") == initial + [-3, -4]
        assert s.backend == "wasix"


def test_checked_overflow_replays_the_failed_feed_once():
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("terms = [high]", inputs={"high": I64_MAX})
        assert s.feed_run("terms.append(2)\nsum(terms)") == I64_MAX + 2
        assert s.backend == "wasix"
        assert s.feed_run("terms") == [I64_MAX, 2]


def test_failed_assertion_keeps_python_progress_and_aliases():
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("values = [12, -3]")
        with pytest.raises(monty.MontyRuntimeError, match="AssertionError"):
            s.feed_run("values.append(8)\nassert sum(values) == 99\nvalues.append(1)")
        assert s.backend == "wasix"
        assert s.feed_run("alias = values\nanswer = alias.append(4)\n[answer, values]") == [
            None,
            [12, -3, 8, 4],
        ]


def test_shadowed_reductions_and_mixed_effects_run_once():
    seen = []

    def consume(values):
        seen.append(values)
        return 41

    with Monty() as pool:
        with pool.checkout() as s:
            s.feed_run("costs = [2, 8]")
            code = "costs.append(-3)\nsum(costs)"
            assert s.feed_run(code, external_lookup={"sum": consume}) == 41
            assert s.backend == "wasix"
        with pool.checkout() as s:
            s.feed_run("costs = [9]")
            code = "costs.append(2)\nnotify(sum(costs))"
            assert s.feed_run(code, external_lookup={"notify": consume}) == 41
        with pool.checkout() as s:
            s.feed_run("costs = []\nlen = 5")
            with pytest.raises(monty.MontyRuntimeError, match="TypeError"):
                s.feed_run("costs.append(9)\nlen(costs)")
            assert s.feed_run("costs") == [9]
    assert seen == [[2, 8, -3], 11]


def test_unrepresentable_state_and_ambiguous_writes_defer():
    plan = lower("a.append(5)\nsum(a)")
    for prior in (None, 1, [True], [1.5], [[2]], [I64_MAX + 1], [0] * (MAX_ITEMS + 1)):
        with pytest.raises(Unsupported):
            plan.run({"a": prior}, {})
    saved = [2]
    with pytest.raises(Unsupported):
        plan.run({"a": saved, "alias": saved}, {})
    assert saved == [2]
    for source in (
        "a = [1]\nb = a",
        "a = [len(a)]",
        "a = [1]\na.append(a)",
        "a = [1]\nb = [2]",
        "a = []\na = 42",
        "a = []\nresult = a.append(4)",
        "a.append(3)\na.append(4, 5)",
        "a.append(1)\na.extend([2])",
        "a = [1]\nsum([k for k in range(3)])",
        "a = [2]\nlen = 9\nlen(a)",
    ):
        assert lower(source) is None


def test_limits_cancel_and_fuel_still_apply(monkeypatch):
    stop = RpcCancellation()
    with Monty(exchanges=1) as pool:
        with pool.checkout() as s:
            s.feed_run("temps = [9]")
            with pytest.raises(monty.MontyRuntimeError, match="limit"):
                s.feed_run("temps.append(1)")
        with pool.checkout(cancel=stop) as s:
            s.feed_run("temps = [9]")
            stop.cancel()
            with pytest.raises(RuntimeError, match="cancelled"):
                s.feed_run("temps.append(7)")
    monkeypatch.setattr(_numeric, "FUEL", 1)
    values = [4, 7]
    with pytest.raises(Unsupported):
        lower("temps.append(9)\nsum(temps)").run({"temps": values}, {})
    assert values == [4, 7]
