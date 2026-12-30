"""Conditional text updates preserve the full string and all assigned globals."""

import struct

import pytest
from wasmer_rl import _numeric, monty
from wasmer_rl._numeric import I64_MAX, MAX_CHARS, MAX_NODES, Unsupported, lower
from wasmer_rl.compiled import Monty


@pytest.mark.parametrize("fragment", ["λ", "e\u0301🍋", "", '\x00\\") (unreachable) (;'])
def test_private_page_holds_every_appended_character(fragment):
    source = f"word = 'あ'\nif k < 0:\n    word += {fragment!r}\n    word = word + word[-1]\nlen(word)"
    plan = lower(source)
    for k in (-9, 0):
        word = "あ" + (fragment if k < 0 else "")
        if k < 0:
            word += word[-1]
        world = plan.program.create()
        assert world.call("run", k) == (len(word), len(word))
        with memoryview(world.snapshot()) as view:
            assert struct.unpack_from(f"<{len(word)}I", view) == tuple(map(ord, word))
        assert plan.run({"k": k}, {}) == ({"word": word}, (len(word),))


def test_nested_conditions_use_live_indices_and_preserve_state():
    source = """
line = '🎳' * copies
score = seed
for cursor in range(start, end, stride):
    if cursor % divisor == 0:
        line += 'ö⏱'
        if score >= 0:
            score -= ord(line[-1])
    elif len(line) > 0:
        line = line + line[cursor % len(line)]
        score += ord(line[-2])
    else:
        line += 'z'
assert score == expected
line
"""
    with Monty() as pool, pool.checkout() as s:
        for copies, start, end, stride, divisor in [
            (-2, 1, 45, 2, 3),
            (4, 66, -37, -5, -4),
            (0, -7, 3, 1, 1),
        ]:
            score, line = 22, "🎳" * copies
            for cursor in range(start, end, stride):
                if cursor % divisor == 0:
                    line += "ö⏱"
                    if score >= 0:
                        score -= ord(line[-1])
                elif line:
                    line += line[cursor % len(line)]
                    score += ord(line[-2])
                else:
                    line += "z"
            inputs = {
                "copies": copies,
                "seed": 22,
                "start": start,
                "end": end,
                "stride": stride,
                "divisor": divisor,
                "expected": score,
            }
            assert s.feed_run(source, inputs=inputs) == line
            assert s.feed_run("score - cursor") == score - cursor
            assert s.backend == "wasm"
        assert s.feed_run("[line, cursor, score]") == [line, cursor, score]
        assert s.backend == "wasix"


def test_skipped_errors_are_never_evaluated_and_traps_preserve_progress():
    source = """
count += 1
text = 'u'
if flag == 1:
    text += 'é'
    text += text[bad]
assert len(text) == expected
"""
    with Monty() as pool:
        for bad, error, partial in [(2, "IndexError", "ué"), (-2, "AssertionError", "uéu")]:
            with pool.checkout() as s:
                args = {"count": 4, "flag": 0, "bad": bad, "expected": 1}
                assert s.feed_run(source, inputs=args) is None
                assert s.backend == "wasm"
                with pytest.raises(monty.MontyRuntimeError, match=error):
                    s.feed_run(source, inputs={"flag": 1})
                assert s.backend == "wasix"
                assert s.feed_run("[count, text]") == [6, partial]


def test_aliases_and_conditional_bindings_remain_python_objects():
    with Monty() as pool:
        with pool.checkout() as s:
            code = "before = 'ñ'\ncopy = before\nif len(before) == 1:\n    before += 'X'\n[copy, before]"
            assert s.feed_run(code) == ["ñ", "ñX"]
            assert s.backend == "wasix"
        with pool.checkout() as s:
            s.feed_run("t = ''\nif len(t) != 0:\n    missing = 8")
            assert s.backend == "wasix"
            with pytest.raises(monty.MontyRuntimeError, match="NameError"):
                s.feed_run("missing")


def test_shadowed_builtin_and_effect_do_not_run_twice():
    seen = []

    def choose(value):
        seen.append(value)
        return -1

    code = "token = 'Ω'\nif len(token) < 0:\n    token += '8'\ntoken"
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(code, external_lookup={"len": choose}) == "Ω8"
        assert s.backend == "wasix"
    assert seen == ["Ω"]
    with pytest.raises(Unsupported):
        lower(code).run({"len": 4}, {})


def test_limits_overflow_and_fuel_are_checked_inside_the_guest(monkeypatch):
    source = "text = 'y' * n\nif n >= 0:\n    text += 'ab'\nlen(text)"
    plan = lower(source)
    assert plan.run({"n": MAX_CHARS - 2}, {}) == ({"text": "y" * (MAX_CHARS - 2) + "ab"}, (MAX_CHARS,))
    with pytest.raises(Unsupported):
        plan.run({"n": MAX_CHARS - 1}, {})
    with pytest.raises(Unsupported):
        lower("a=''\nif i+1 > 0:\n    a+='λ'\na").run({"i": I64_MAX}, {})
    assert lower("t=''\nt += '" + "z" * (MAX_NODES + 1) + "'") is None
    assert lower("t=''\nt += " + r"'\ud800'") is None
    monkeypatch.setattr(_numeric, "FUEL", 5)
    with pytest.raises(Unsupported):
        lower(source).run({"n": 25}, {})


def test_zero_trip_and_large_escaped_state_transfer_to_python():
    with Monty() as pool:
        with pool.checkout() as s:
            s.feed_run("value = 'abc'\nfor item in range(0):\n    if item < 1:\n        value += 'x'")
            assert s.backend == "wasix"
            assert s.feed_run("value") == "abc"
            with pytest.raises(monty.MontyRuntimeError, match="NameError"):
                s.feed_run("item")
        with pool.checkout() as s:
            code = "data = '🛴' * 5400\nfor i in range(100):\n    if i >= 0:\n        data += '🛴'\nlen(data)"
            assert s.feed_run(code) == 5500
            assert s.backend == "wasix"
            assert s.feed_run("[i, data[-1]]") == [99, "🛴"]
