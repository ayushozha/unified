"""Code points come from checked guest loads. Strings persist as complete JSON values."""

import struct

import pytest
from wasmer_rl import _numeric, monty
from wasmer_rl._numeric import I64_MIN, MAX_CHARS, MAX_SOURCE, Unsupported, lower
from wasmer_rl.compiled import Monty


@pytest.mark.parametrize("unit", ["Az", "e\u0301", "猫⛵🐝", "\x00\\\") (unreachable) (;"])
def test_literal_bytes_and_both_kinds_of_index(unit):
    source = f"label = copies * {unit!r}\nord(label[position])"
    plan = lower(source)
    expected = unit * 7
    before = plan.program.create()
    assert before.call("run", 7, -2) == (len(expected), ord(expected[-2]))
    with memoryview(before.snapshot()) as view:
        assert struct.unpack_from(f"<{len(expected)}I", view) == tuple(map(ord, expected))
    for position in (-len(expected), -1, 0, len(expected) - 1):
        updates, reply = plan.run({"copies": 7, "position": position}, {})
        assert updates == {"label": expected}
        assert reply == (ord(expected[position]),)
    for position in (I64_MIN, -len(expected) - 1, len(expected)):
        with pytest.raises(Unsupported):
            plan.run({"copies": 7, "position": position}, {})


def test_immutable_replacement_and_empty_repetitions(monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    with Monty() as pool, pool.checkout() as s:
        for copies in (5, 1, 0, -3, 2):
            assert s.feed_run("unit = 'Ωa' * n\nunit", inputs={"n": copies}) == "Ωa" * copies
        assert s.feed_run("unit = '' * 99\nlen(unit)") == 0
        assert s.feed_run("unit = '猫📍q'\nunit[-2]") == "📍"
        assert s.feed_run("unit = '🏔️'\nunit[1]") == "\ufe0f"
        assert s.backend == "wasm"


def test_changing_stride_and_repeated_indices_keep_all_globals():
    program = """
word = '日a🙂é' * rounds
score = seed
for pos in range(len(word) - 1, -1, -stride):
    column = (pos * factor - offset) % len(word)
    score += ord(word[column]) - ord(word[-pos - 1])
assert score == expected
"""
    with Monty() as pool, pool.checkout() as s:
        for n, step, factor, offset in [(2, 3, 5, -11), (27, 8, -2, 3), (11, 1, 1, 10)]:
            word = "日a🙂é" * n
            score = -37
            for pos in range(len(word) - 1, -1, -step):
                column = (pos * factor - offset) % len(word)
                score += ord(word[column]) - ord(word[-pos - 1])
            data = {"rounds": n, "stride": step, "factor": factor, "offset": offset}
            assert s.feed_run(program, inputs={**data, "seed": -37, "expected": score}) is None
            assert s.feed_run("score + pos + column") == score + pos + column
            assert s.backend == "wasm"
        assert s.feed_run("[word, score, pos, column]") == [word, score, pos, column]
        assert s.backend == "wasix"


def test_late_failure_preserves_python_progress():
    source = """
token = 'ß🍏a'
score = 0
for j in range(-len(token), len(token) + 1):
    score += ord(token[j])
"""
    with Monty() as pool, pool.checkout() as s:
        with pytest.raises(monty.MontyRuntimeError, match="IndexError"):
            s.feed_run(source)
        assert s.feed_run("[j, token, score]") == [3, "ß🍏a", 2 * sum(map(ord, "ß🍏a"))]
        assert s.backend == "wasix"


def test_shadowed_builtins_and_external_calls_delegate_once():
    source = "unit = 'Σπ' * 5\nord(unit[-1])"
    seen = []

    def capture(value):
        seen.append(value)
        return 97

    with Monty() as pool:
        with pool.checkout() as s:
            assert s.feed_run(source, external_lookup={"ord": capture}) == 97
            assert s.backend == "wasix"
        with pool.checkout() as s:
            s.feed_run("ord = 8")
            with pytest.raises(monty.MontyRuntimeError, match="TypeError"):
                s.feed_run(source)
            assert s.feed_run("unit[-1]") == "π"
        with pool.checkout() as s:
            s.feed_run("unit = 'Å' * 88")
            assert s.feed_run("save(19)", external_lookup={"save": capture}) == 97
            assert s.backend == "wasix"
    assert seen == ["π", 19]
    plan = lower("msg = 'abc'\nt = 0\nfor i in range(len(msg)):\n    t += ord(msg[i])\nt")
    for builtin in ("range", "len", "ord"):
        with pytest.raises(Unsupported):
            plan.run({builtin: 7}, {})
        with pytest.raises(Unsupported):
            plan.run({}, {builtin: capture})


def test_large_string_survives_scalar_feeds_and_later_fallback():
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run("word = '🚲xy' * n\nlen(word)", inputs={"n": 4300}) == 12900
        assert s.feed_run("answer = n * 3 - 7\nanswer") == 12893
        assert s.feed_run("answer += 3\nanswer") == 12896
        assert s.backend == "wasm"
        assert s.feed_run("[word[:3], word[-3:], answer, len(word)]") == ["🚲xy", "🚲xy", 12896, 12900]
        assert s.backend == "wasix"


def test_transfer_includes_earlier_strings_and_later_scalar_growth():
    with Monty() as pool:
        with pool.checkout() as s:
            s.feed_run("prefix = 'x' * 12000")
            assert s.feed_run("tail = '🚲' * n\nlen(tail)", inputs={"n": 4800}) == 4800
            assert s.backend == "wasix"
            assert s.feed_run("[len(prefix), tail[-1], n]") == [12000, "🚲", 4800]
        with pool.checkout() as s:
            s.feed_run("series = '🚲' * 5340", inputs={"seed": 2**61})
            assert s.backend == "wasm"
            keys = [f"count_for_unrelated_measurement_{i}" for i in range(20)]
            s.feed_run("\n".join(f"{key}=seed" for key in keys))
            assert s.backend == "wasix"
            assert s.feed_run(f"len(series) + {keys[-1]}") == 5340 + 2**61


def test_future_oversize_transfer_fails_without_losing_the_prior_state():
    with Monty() as pool, pool.checkout() as s:
        s.feed_run("series = '🚲' * 5400")
        with pytest.raises(monty.MessageLimitError):
            s.feed_run("#" + "x" * 1024 + "\nseries[0]")
        assert s.backend == "wasm"
        assert s.feed_run("len(series)") == 5400
        assert s.backend == "wasix"


def test_surrogate_and_nonliteral_unicode_defer_to_python():
    source = r"unit = '\ud800'" + "\nord(unit[0])"
    assert lower(source) is None
    with Monty() as pool, pool.checkout() as s:
        assert s.feed_run(source) == 0xD800
        assert s.backend == "wasix"
    for code in ("ε = 2", "x = 1 # ☆", "text = '界' * n\ntext[1:]", "x = 'a'\nx.append(3)"):
        assert lower(code) is None


def test_byte_page_and_fuel_limits(monkeypatch):
    source = "text = 'z' * n\nlen(text)"
    assert lower("text = '" + "界" * (MAX_SOURCE // 2) + "'") is None
    plan = lower(source)
    assert plan.run({"n": MAX_CHARS}, {}) == ({"text": "z" * MAX_CHARS}, (MAX_CHARS,))
    for count in (MAX_CHARS + 1, 2**31, -(2**31) - 1):
        with pytest.raises(Unsupported):
            plan.run({"n": count}, {})
    monkeypatch.setattr(_numeric, "FUEL", 1)
    with pytest.raises(Unsupported):
        lower(source).run({"n": 64}, {})
