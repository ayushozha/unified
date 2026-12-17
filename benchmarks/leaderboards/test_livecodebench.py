import io
import json
import os
from pathlib import Path

import guest_livecodebench as guest
import livecodebench as lcb
import pytest


@pytest.mark.parametrize(
    "answer", ["4", "assert f() == 4", "[ANSWER]\nassert f()==4\n[/ANSWER]", "4.0", "+4"]
)
def test_literal_and_assertion(answer):
    assert guest.grade(answer, "f()", "4")


@pytest.mark.parametrize(
    "bad",
    [
        "",
        "1+3",
        "f()",
        "assert g() == 4",
        "assert f() == f()",
        "abs(-4)",
        "9" * 1025,
        "4 if True else 0",
        "[ANSWER]4",
        "assert f() != 4",
        "4\nprint(4)",
        "True",
    ],
)
def test_invalid_is_wrong(bad):
    assert not guest.grade(bad, "f()", "4")


def test_incomplete_or_wrong_grade():
    with pytest.raises(RuntimeError):
        lcb.score(lambda *_: b"[null]", [("1", "f(0)", "1")])
    with pytest.raises(ValueError):
        lcb.report([{"id": "sample_0"}], [])
    with pytest.raises(ValueError):
        lcb.join([{"id": "sample_0"}], io.BytesIO(b'{"id":"sample_0","answer":4}'))


@pytest.mark.skipif("UNIFIED_TASK_CACHE" not in os.environ, reason="prepare Execution v2 first")
def test_execution_v2_complete_split_in_guest():
    from wasix_image import python_image

    rows = lcb.tasks(Path(os.environ["UNIFIED_TASK_CACHE"]))
    assert len(rows) == 479
    assert all(set(prompt) == {"id", "code", "input"} for prompt in lcb.prompts(rows))
    answers = io.BytesIO()
    for task in reversed(rows):
        prediction = {"id": task["id"], "answer": f"assert {task['input']} == {task['output']}"}
        answers.write((json.dumps(prediction) + "\n").encode())
    answers.seek(0)
    triples = lcb.join(rows, answers)
    with python_image(lcb.BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        grades = lcb.score(execute, triples)
        assert grades == [True] * 479
        assert lcb.report(rows, grades)["pass@1"] == 100
        copied = [(call, call, target) for _, call, target in triples]
        assert not any(lcb.score(execute, copied, 100))
        assert lcb.score(execute, [("1+3", "f()", "4"), ("4", "f()", "4")]) == [False, True]
