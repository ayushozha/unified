"""Validate real key and value storage, private scope and safe dictionary refusal."""

import struct

import pytest
from wasmer_rl import _numeric, monty
from wasmer_rl._numeric import I64_MAX, I64_MIN, PAGE, Unsupported, lower
from wasmer_rl.compiled import Monty

CELL = struct.Struct("<qqq")


def table_slots(pages):
    cells = (pages * PAGE - 8) // CELL.size
    return 1 << (cells.bit_length() - 1)


def read_table(world):
    with memoryview(world.snapshot()) as view:
        count = struct.unpack_from("<q", view)[0]
        result = {}
        for pos in range(table_slots(len(view) // PAGE)):
            used, key, value = CELL.unpack_from(view, 8 + pos * CELL.size)
            if used:
                assert used == 1
                assert key not in result
                result[key] = value
            else:
                assert key == value == 0
        assert count == len(result)
        return result


def test_collisions_wrap_and_duplicates_replace_the_actual_values(monkeypatch):
    monkeypatch.setattr(_numeric, "LIST_PAGES", 1)
    gap = table_slots(1)
    plan = lower("len({(j % 9) * gap - 1: j*j+3 for j in range(-12, stop, 2)})")
    for stop in (49, -7, -19):
        expected = {(j % 9) * gap - 1: j * j + 3 for j in range(-12, stop, 2)}
        world = plan.program.create()
        assert read_table(world) == {}
        inputs = {"stop": stop, "gap": gap}
        assert world.call("run", *(inputs[k] for k in plan.reads)) == len(expected)
        assert read_table(world) == expected


@pytest.mark.parametrize("start", [I64_MIN, -2, I64_MAX - 3])
def test_signed_keys_have_no_reserved_sentinel(start, monkeypatch):
    monkeypatch.setattr(_numeric, "LIST_PAGES", 1)
    plan = lower("len({start+i: -i for i in range(4)})")
    world = plan.program.create()
    assert world.call("run", start) == 4
    assert read_table(world) == {start + i: -i for i in range(4)}


def test_changed_bounds_and_shadowing_preserve_outer_scope():
    source = """
size = len({(index + offset) // divisor: index & 255 for index in range(index, end, step)})
assert expected == size
size + index
"""
    assert lower(source).writes == ("size",)
    with Monty() as pool, pool.checkout() as s:
        for index, end, step, divisor in [(-20, 31, 3, -7), (90, -52, -4, 13), (1, 1, 2, 2), (9, -1, 1, -4)]:
            values = {(j - 17) // divisor: j & 255 for j in range(index, end, step)}
            inputs = {
                "index": index,
                "end": end,
                "step": step,
                "offset": -17,
                "divisor": divisor,
                "expected": len(values),
            }
            assert s.feed_run(source, inputs=inputs) == len(values) + index
            assert s.feed_run("index") == index
            assert s.backend == "wasm"
        assert s.feed_run("[index, size, offset]") == [index, len(values), -17]
        assert s.backend == "wasix"


def test_replaced_values_and_key_expressions_can_still_trap():
    for source in (
        "len({0: 9 // (k - 2) for k in range(8)})",
        "len({k % (k - 3): 1 for k in range(6)})",
        "len({k: wide+k for k in range(3)})",
        "len({wide+k: -1 for k in range(3)})",
        "len({k: k for k in range(2, 7, 0)})",
    ):
        with pytest.raises(Unsupported):
            lower(source).run({"wide": I64_MAX}, {})
    with Monty() as pool, pool.checkout() as s:
        with pytest.raises(monty.MontyRuntimeError, match="ZeroDivisionError"):
            s.feed_run("len({0: 9 // (k-2) for k in range(8)})")
        assert s.backend == "wasix"
        with pytest.raises(monty.MontyRuntimeError, match="NameError"):
            s.feed_run("k")


def test_assertion_failure_keeps_exact_progress_and_no_generator_binding():
    source = "attempt += 1\nassert len({k%3: k for k in range(stop)}) == expected"
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(source, inputs={"attempt": 0, "stop": 12, "expected": 3}) is None
        assert s.backend == "wasm"
        with pytest.raises(monty.MontyRuntimeError, match="AssertionError"):
            s.feed_run(source, inputs={"stop": 2})
        assert s.backend == "wasix"
        assert s.feed_run("attempt") == 2
        with pytest.raises(monty.MontyRuntimeError, match="NameError"):
            s.feed_run("k")


def test_probe_cycle_capacity_and_fuel(monkeypatch):
    monkeypatch.setattr(_numeric, "LIST_PAGES", 1)
    limit = table_slots(1)
    plan = lower("len({i: i for i in range(limit)})")
    assert plan.run({"limit": limit}, {}) == ({}, (limit,))
    with pytest.raises(Unsupported):
        plan.run({"limit": limit + 1}, {})
    repeat = lower("len({i % limit: i for i in range(limit+8)})")
    assert repeat.run({"limit": limit}, {}) == ({}, (limit,))
    monkeypatch.setattr(_numeric, "FUEL", 300)
    with pytest.raises(Unsupported):
        lower("len({i * gap: i for i in range(60)})").run({"gap": limit}, {})


def test_shadowed_builtins_and_external_calls_use_python_once():
    plan = lower("len({j: j*j for j in range(n)})")
    for key in ("len", "range"):
        with pytest.raises(Unsupported):
            plan.run({"n": 5, key: 2}, {})
        with pytest.raises(Unsupported):
            plan.run({"n": 5}, {key: lambda _: 1})
    for n in (True, 3.0, I64_MAX + 1):
        with pytest.raises(Unsupported):
            plan.run({"n": n}, {})
    events = []

    def visit(kind, value):
        events.append((kind, value))
        return value % 2

    with Monty() as pool, pool.checkout() as s:
        code = "len({visit('key', j): visit('value', j) for j in range(5)})"
        assert s.feed_run(code, external_lookup={"visit": visit}) == 2
        assert events == [(kind, j) for j in range(5) for kind in ("key", "value")]
        assert s.backend == "wasix"


def test_no_escape_aliasing_or_unsupported_shapes():
    for code in (
        "result = {i: i for i in range(3)}",
        "sum({i:i for i in range(4)})",
        "len({i: i for i in range(4) if i > 2})",
        "len({i: j for i in range(2) for j in range(4)})",
        "len({i: (j := i) for i in range(3)})",
        "len({(i,): i for i in range(4)})",
        "len({i: 'word' for i in range(3)})",
        "n = len({i: i for i in range(2)})\nlen({j: j for j in range(n)})",
        "for j in range(4):\n    n = len({k: j for k in range(3)})",
        "items = []\nlen({i: i for i in range(4)})",
        "n = len({i: i for i in range(3)})\nnotify(n)",
        "len = 9\nlen({i: i for i in range(4)})",
    ):
        assert lower(code) is None
