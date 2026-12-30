"""Check the values in guest memory as well as observable Python behavior."""

import struct

import pytest
from wasmer_rl import _numeric, monty
from wasmer_rl._numeric import I64_MAX, Unsupported, lower
from wasmer_rl.compiled import Monty


@pytest.mark.parametrize(
    ("source", "result", "cells"),
    [
        ("len([() for _ in range(3)])", 3, (3, 0, 8, 8, 8)),
        ("len([(x, -x) for x in range(5, -3, -3)])", 3, (3, 5, -5, 2, -2, -1, 1)),
        ("sum([i*i-2 for i in range(-3, 4, 2)])", 12, (4, 7, -1, -1, 7)),
        ("assert len([(i, i+1, i%3) for i in range(2)]) == 2", None, (2, 0, 1, 0, 1, 2, 1)),
    ],
)
def test_guest_stores_every_row(source, result, cells):
    plan = lower(source)
    assert plan.reads == plan.writes == ()
    world = plan.program.create()
    assert world.call("run") == result
    with memoryview(world.snapshot()) as view:
        assert struct.unpack_from("<" + "q" * len(cells), view) == cells
    with memoryview(plan.program.create().snapshot()) as blank:
        assert not any(blank[: 8 * len(cells)])


def test_changed_bounds_and_shadowed_iteration_target():
    source = (
        "total = sum([(x * scale - 7) // 3 for x in range(x, end, step)])\n"
        "assert expected == total\n"
        "assert len([(k,) for k in range(x, end, step)]) == size\n"
        "total + x"
    )
    with Monty() as pool, pool.checkout() as s:
        for x, end, step, scale in [(-19, 44, 2, 7), (94, -35, -6, -2), (7, 7, 2, 8), (3, 19, -1, 0)]:
            values = [(v * scale - 7) // 3 for v in range(x, end, step)]
            args = {
                "x": x,
                "end": end,
                "step": step,
                "scale": scale,
                "expected": sum(values),
                "size": len(values),
            }
            assert s.feed_run(source, inputs=args) == sum(values) + x
            assert s.feed_run("x") == x
            assert s.backend == "wasm"
        assert lower(source).writes == ("total",)


def test_outer_loop_reuses_storage_and_keeps_its_iterator():
    code = "t=0\nfor i in range(n):\n    t += sum([i*i for i in range(i)])\nt"
    with Monty() as pool, pool.checkout() as s:
        for n in (12, 2, 9):
            expected = sum(sum(j * j for j in range(i)) for i in range(n))
            assert s.feed_run(code, inputs={"n": n}) == expected
            assert s.feed_run("i") == n - 1
            assert s.backend == "wasm"


def test_false_assertion_preserves_python_progress_and_fails_once():
    code = "counter += 1\nassert len([(i, i*factor) for i in range(n)]) == want"
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(code, inputs={"counter": 0, "n": 9, "want": 9, "factor": -5}) is None
        assert s.backend == "wasm"
        with pytest.raises(monty.MontyRuntimeError, match="AssertionError"):
            s.feed_run(code, inputs={"want": 8})
        assert s.backend == "wasix"
        assert s.feed_run("counter") == 2
        with pytest.raises(monty.MontyRuntimeError, match="NameError"):
            s.feed_run("i")


def test_traps_preserve_element_errors_and_wide_sums():
    with Monty() as pool:
        with pool.checkout() as s:
            with pytest.raises(monty.MontyRuntimeError, match="ZeroDivisionError"):
                s.feed_run("len([(i, 7 // (i-3)) for i in range(6)])")
            assert s.backend == "wasix"
        with pool.checkout() as s:
            assert s.feed_run("sum([v for _ in range(2)])", inputs={"v": I64_MAX}) == 2 * I64_MAX
            assert s.backend == "wasix"
    for source in (
        "len([v+1 for _ in range(2)])",
        "sum([i for i in range(v-1, v, 2)])",
        "len([() for i in range(1, 7, 0)])",
    ):
        with pytest.raises(Unsupported):
            lower(source).run({"v": I64_MAX}, {})


def test_shadowing_and_invalid_input_defer_before_effects():
    source = "sum([i for i in range(n)])"
    for reducer in ("sum", "len"):
        plan = lower(f"{reducer}([i for i in range(n)])")
        for key in ("range", reducer):
            with pytest.raises(Unsupported):
                plan.run({"n": 3, key: 7}, {})
            with pytest.raises(Unsupported):
                plan.run({"n": 3}, {key: lambda *_: 1})
    for invalid in (False, 3.5, "6", I64_MAX + 1):
        with pytest.raises(Unsupported):
            plan.run({"n": invalid}, {})
    calls = []
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(source, inputs={"n": 3}) == 3
        assert s.feed_run(source, external_lookup={"sum": calls.append}) is None
        assert calls == [[0, 1, 2]]
        assert s.backend == "wasix"
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("len = 8")
        with pytest.raises(monty.MontyRuntimeError, match="TypeError"):
            s.feed_run("len([i for i in range(7)])")
        assert s.backend == "wasix"


def test_capacity_and_fuel_are_hard_limits(monkeypatch):
    monkeypatch.setattr(_numeric, "LIST_PAGES", 1)
    for item, width in (("i", 8), ("(i,i,i,i)", 32)):
        plan = lower(f"len([{item} for i in range(n)])")
        limit = (_numeric.PAGE - 8) // width
        assert plan.run({"n": limit}, {}) == ({}, (limit,))
        with pytest.raises(Unsupported):
            plan.run({"n": limit + 1}, {})
    monkeypatch.setattr(_numeric, "FUEL", 100)
    with pytest.raises(Unsupported):
        lower("sum([i for i in range(500)])").run({}, {})


def test_effects_and_unsupported_shapes_keep_the_interpreter():
    for code in (
        "sum([i for i in range(5) if i])",
        "len([i+j for i in range(4) for j in range(2)])",
        "sum([(i,) for i in range(5)])",
        "len([(1,2,3,4,5) for i in range(4)])",
        "len([(seen := i) for i in range(5)])",
        "len([sum([j for j in range(i)]) for i in range(2)])",
        "len=3\nlen([i for i in range(1)])",
        "assert sum([x for x in range(3)]) == 1, 'message'",
        "a=sum([i for i in range(2)])\nnotify(a)",
    ):
        assert lower(code) is None
    calls = []
    with Monty() as pool, pool.checkout() as s:
        code = "size=len([visit(i) for i in range(3)])\nnotify(size)\nsize"
        assert s.feed_run(code, external_lookup={"visit": calls.append, "notify": calls.append}) == 3
        assert calls == [0, 1, 2, 3]
        assert s.backend == "wasix"
