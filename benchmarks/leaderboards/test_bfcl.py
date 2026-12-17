import io
import json
import os
import sys
from pathlib import Path

import bfcl
import pytest


@pytest.mark.parametrize(
    "calls", [None, "none", {}, [{}], [{"a": {}, "b": {}}], [{"": {}}], [{"run": 3}], [{"go": {}}] * 33]
)
def test_bad_format_cannot_count_as_abstention(calls):
    stream = io.BytesIO(json.dumps({"id": "one", "calls": calls}).encode())
    with pytest.raises(ValueError, match="decoded"):
        bfcl.join([{"id": "one"}], stream)


def test_unscored_result_blocks_category():
    rows = [{"id": "one", "category": "foo"}, {"id": "two", "category": "foo"}]
    counts = bfcl.report(rows, [True, None])["categories"]["foo"]
    assert counts == {"total": 2, "unscored": 1, "accuracy": None, "correct": 1}
    with pytest.raises(ValueError):
        bfcl.report(rows, [True])


def test_no_extra_result_slot():
    with pytest.raises(RuntimeError):
        bfcl.score(lambda *_: b"[true,true]", [("irrelevance", [], None, [])])


def unit_jobs():
    parameters = {"required": ["x"], "properties": {"x": {"type": "integer"}, "opt": {"type": "string"}}}
    functions = [{"name": "demo.add", "parameters": parameters}]
    truth = [{"demo.add": {"x": [3], "opt": ["", "word"]}}]
    good = {"demo.add": {"x": 3}}
    other = {"demo.add": {"x": 0}}
    return [
        ("simple_python", functions, truth, [good]),
        ("simple_python", functions, truth, [{"demo.add": {"x": "3"}}]),
        ("simple_python", functions, truth, [{"demo.add": {"x": 3, "opt": "WORD"}}]),
        ("simple_python", functions, truth, [{"demo_add": {"x": 3}}]),
        ("simple_python", functions, truth, [{"demo.add": {}}]),
        ("parallel", functions, [*truth, {"demo.add": {"x": [0]}}], [other, good]),
        ("parallel", functions, [*truth, {"demo.add": {"x": [0]}}], [good, good]),
        ("live_relevance", functions, None, [good]),
        ("live_relevance", functions, None, []),
        ("live_irrelevance", functions, None, []),
        ("irrelevance", functions, None, [good]),
    ]


@pytest.mark.skipif("UNIFIED_TASK_CACHE" not in os.environ, reason="prepare pinned BFCL files first")
def test_all_categories_private_guest():
    from wasix_image import python_image

    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "wlk"))
    from bfcl_grading import nonlive, select

    cache = Path(os.environ["UNIFIED_TASK_CACHE"])
    rows = bfcl.tasks(cache)
    assert len(rows) == 3491
    prompts = list(bfcl.prompts(rows))
    assert all(
        set(p) == {"id", "question", "function"} and len(bytes.fromhex(p["id"])) == 32 for p in prompts
    )
    assert len({r["category"] for r in rows[:80]}) > 5
    empty = io.BytesIO(
        b"".join((json.dumps({"id": r["id"], "calls": []}) + "\n").encode() for r in reversed(rows))
    )
    jobs = bfcl.join(rows, empty)
    with python_image(
        bfcl.BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]
    ) as execute:
        bfcl.install(execute, cache)
        cases = unit_jobs()
        assert bfcl.score(execute, cases) == [
            True,
            False,
            True,
            False,
            False,
            True,
            False,
            True,
            False,
            True,
            False,
        ]
        verdicts = bfcl.score(execute, jobs)
        assert verdicts == ["irrelevance" in r["category"] for r in rows]
        assert sum(verdicts) == 1124
        assert len(bfcl.report(rows, verdicts)["categories"]) == 11
        controls = [select(row, True) for row in rows if nonlive(row)]
        assert bfcl.score(execute, controls) == [True] * 1000
