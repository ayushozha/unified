import io
import json
import os
from pathlib import Path

import guest_math500
import math500
import pytest

ROWS = [
    {"unique_id": "first", "problem": "Two plus one?", "answer": "3", "solution": "secret"},
    {"unique_id": "second", "problem": "Four plus one?", "answer": "5"},
]


def lines(*rows):
    return io.BytesIO(b"".join(json.dumps(r).encode() + b"\n" for r in rows))


def test_solver_view_and_join():
    public = list(math500.prompts(ROWS))
    assert public[0] == {"unique_id": "first", "problem": "Two plus one?"}
    pairs = math500.join(
        ROWS, lines({"unique_id": "second", "answer": "a"}, {"unique_id": "first", "answer": "b"})
    )
    assert pairs == [("b", "3"), ("a", "5")]
    result = math500.report(ROWS, [True, None])
    assert result["unscored"] == 1 and result["accuracy"] is None
    assert result["verdicts"] == {"first": True, "second": None}


@pytest.mark.parametrize(
    "bad",
    [
        {},
        {"unique_id": "unknown", "answer": "a"},
        {"unique_id": "first", "answer": "a"},
        {"unique_id": "second", "answer": "🧮" * 65},
        {"unique_id": "second", "answer": True},
        {"unique_id": "second", "answer": None},
        {"unique_id": "second", "answer": "b", "extra": 1},
        ["second", "b"],
        {"unique_id": "second", "answer": "a" * 4096},
    ],
)
def test_malformed_submission(bad):
    with pytest.raises(ValueError):
        math500.join(ROWS, lines({"unique_id": "first", "answer": "3"}, bad))


def test_require_complete_unique_split():
    good = {"unique_id": "first", "answer": "3"}
    with pytest.raises(ValueError, match="missing"):
        math500.join(ROWS, lines(good))
    with pytest.raises(ValueError, match="extra"):
        math500.join(ROWS[:1], lines(good, good))
    with pytest.raises(ValueError, match="duplicate JSON field"):
        math500.join(ROWS[:1], io.BytesIO(b'{"unique_id":"first","answer":"1","answer":"3"}'))
    with pytest.raises(ValueError, match="incomplete"):
        math500.report(ROWS, [True])


@pytest.mark.parametrize("output", [b"[]", b"[1]", b'{"correct":true}', b"[true,true]", b'["false"]'])
def test_missing_or_wrong_guest_results(output):
    with pytest.raises(RuntimeError):
        math500.score(lambda *_: output, [("a", "a")])


def test_tamper_rejected_locally(tmp_path):
    (tmp_path / math500.DATA.name).write_bytes(b"x" * math500.DATA.size)
    with pytest.raises(ValueError, match="digest"):
        math500.DATA.prepare(tmp_path)
    with pytest.raises(ValueError, match="digest"):
        math500.tasks(tmp_path)


def test_restricted_expression_parser():
    assert guest_math500.admissible("(sqrt(2)*pi + 2x)-(4.5+x^2)")
    for bad in ["name(1)", "a.b", "[7]", "x**5", "x^99", "x^(2+4)", "1e120", "9" * 33, "x = 3"]:
        assert not guest_math500.admissible(bad)


@pytest.mark.skipif("UNIFIED_TASK_CACHE" not in os.environ, reason="prepare MATH-500 assets first")
def test_offline_split_and_symbolic_grading():
    from wasix_image import python_image

    cache = Path(os.environ["UNIFIED_TASK_CACHE"])
    tasks = math500.tasks(cache)
    prompts = list(math500.prompts(tasks))
    assert len(prompts) == 500 and all(set(r) == {"unique_id", "problem"} for r in prompts)
    answers = [{k: r[k] for k in ("unique_id", "answer")} for r in tasks]
    pairs = math500.join(tasks, lines(*reversed(answers)))
    with python_image("math", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        math500.install(execute, cache)
        assert math500.score(execute, pairs) == [True] * 500
        assert math500.score(execute, [("", target) for _, target in pairs]) == [False] * 500
        mixed = [
            ("42", "42"),
            ("2x", "x+x"),
            ("4", "3"),
            ("(1,2)", "(2,1)"),
            ("0.5", r"\frac{1}{2}"),
            ("", "3"),
            ("2/4", "1/2"),
            ("x**x", "x"),
            ("2x", "x+x"),
        ]
        assert math500.score(execute, mixed) == [True, True, False, False, True, False, False, None, True]
