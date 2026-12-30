"""Independent arithmetic oracles and rejection cases for periodic reductions."""

import random

import pytest
from wasmer_rl._numeric import I64_MAX, I64_MIN, Unsupported, lower
from wasmer_rl.compiled import Monty

SQUARE = "for i in range(lo, hi, step):\n    s += i*i % d\ns"


def expected(lo, hi, d):
    cycles, tail = divmod(hi - lo, d)
    values = [i * i % d for i in range(lo, lo + d)]
    return cycles * sum(values) + sum(values[:tail])


def test_billion_iterations_fit_in_the_existing_fuel_budget():
    loop = lower(SQUARE)
    for start, divisor in [(0, 1), (29, 271), (481, 1009)]:
        stop = start + 1_000_000_000
        state, values = loop.run({"s": -11, "lo": start, "hi": stop, "step": 1, "d": divisor}, {})
        exact = expected(start, stop, divisor) - 11
        assert values == (exact,)
        assert state == {"i": stop - 1, "s": exact}


def test_arbitrary_boundaries_and_read_only_coefficients():
    code = "for j in range(a,b):\n    acc -= (j*j - factor*j + c) % m\nacc"
    loop = lower(code)
    rng = random.Random(221)
    for _ in range(384):
        start = rng.randrange(-40, 50)
        stop = start + rng.randrange(1, 901)
        factor = rng.randrange(-3, 61)
        c = rng.randrange(-50, 21)
        m = rng.choice([-7, 1, 2, 13, 27, 73, 317, 1173])
        acc = rng.randrange(-200, 200)
        exact = acc - sum((j * j - factor * j + c) % m for j in range(start, stop))
        state, values = loop.run({"acc": acc, "a": start, "b": stop, "factor": factor, "c": c, "m": m}, {})
        assert state == {"acc": exact, "j": stop - 1}
        assert values == (exact,)


def test_negative_polynomial_and_separate_nested_loops():
    code = (
        "s=0\nfor x in range(5):\n    for i in range(stop):\n        s += (x-i) % 11\n"
        "for j in range(1, stop):\n    s -= (-j) % 17\ns"
    )
    with Monty() as pool, pool.checkout() as sess:
        for stop in (3, 77, 1_000_009, 55):

            def sequence(x, first, d, stop):
                q, r = divmod(stop - first, d)
                return q * d * (d - 1) // 2 + sum((x - z) % d for z in range(first, first + r))

            target = sum(sequence(x, 0, 11, stop) for x in range(5)) - sequence(0, 1, 17, stop)
            assert sess.feed_run(code, inputs={"stop": stop}) == target
            assert sess.feed_run("x+i+j") == 4 + 2 * (stop - 1)
            assert sess.backend == "wasm"


@pytest.mark.parametrize(
    "lo,hi,step,d",
    [
        (15, -4, -1, 7),
        (-7, 101, 1, 5),
        (0, 27, 2, 3),
        (1, 55, 1, -3),
        (0, 13, 1, 1 << 40),
        (1 << 31, (1 << 31) + 33, 1, 3),
    ],
)
def test_slow_path_range_variants(lo, hi, step, d):
    state, values = lower(SQUARE).run({"s": 13, "lo": lo, "hi": hi, "step": step, "d": d}, {})
    items = range(lo, hi, step)
    assert state["i"] == items[-1]
    assert values == (13 + sum(i * i % d for i in items),)


@pytest.mark.parametrize(
    "body",
    [
        "s += (s*i)%7",
        "s += i%s",
        "s += i%i",
        "s += (i//3)%7",
        "s += (i^7)%5",
        "s += i%3\n    i=8",
        "i += i%11",
    ],
)
def test_no_rewrite_of_dependencies_or_other_operators(body):
    code = f"for i in range(1,201):\n    {body}\ns"
    state, values = lower(code).run({"s": 4}, {})
    expected_s = 4
    for i in range(1, 201):
        if body == "s += (s*i)%7":
            expected_s += expected_s * i % 7
        elif body == "s += i%s":
            expected_s += i % expected_s
        elif body == "s += (i//3)%7":
            expected_s += (i // 3) % 7
        elif body == "s += (i^7)%5":
            expected_s += (i ^ 7) % 5
        elif "\n" in body:
            expected_s += i % 3
    assert values == (expected_s,)
    assert state["i"] == (8 if "\n" in body else 202 if body.startswith("i ") else 200)


@pytest.mark.parametrize(
    "change",
    [
        {"hi": 0},
        {"step": 0},
        {"step": -1},
        {"d": 0},
        {"s": I64_MAX},
        {"lo": 1 << 32, "hi": (1 << 32) + 10},
        {"range": 1},
        {"d": True},
    ],
)
def test_failed_guards_retain_traps_without_partial_writes(change):
    data = {"s": 0, "lo": 0, "hi": 100, "step": 1, "d": 3}
    data.update(change)
    before = data.copy()
    with pytest.raises(Unsupported):
        lower(SQUARE).run(data, {})
    assert data == before


def test_checked_final_value_at_both_signed_limits():
    for op, seed in [("+", I64_MAX - 50), ("-", I64_MIN + 50)]:
        plan = lower(f"for i in range(100):\n    s {op}= i%2\ns")
        assert plan.run({"s": seed}, {})[1] == (I64_MAX if op == "+" else I64_MIN,)
        with pytest.raises(Unsupported):
            plan.run({"s": seed + (1 if op == "+" else -1)}, {})
