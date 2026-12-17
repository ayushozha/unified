"""Reductions consume real replies in order and never reissue a side effect."""

import json

import pytest
from wasmer_rl import RpcCancellation
from wasmer_rl.compiled import Monty
from wasmer_rl.monty import MontyRuntimeError

SOURCE = """score = 7
for k in range(count):
    scores = read(k, scale=k%5)
    for info in scores:
        score += info['n'] * info['points']
score"""


def test_changing_replies_and_partial_tail_preserve_state_and_calls(monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    seen = []
    records = []

    def read(k, *, scale):
        seen.append((k, scale))
        records[:] = [{"n": v - k, "points": -scale, "extra": f"batch{k}"} for v in range(k + 1)]
        return records

    expected = 7 + sum((v - k) * -(k % 5) for k in range(38) for v in range(k + 1))
    with Monty() as m, m.checkout() as s:
        assert s.feed_run(SOURCE, inputs={"count": 38}, external_lookup={"read": read}) == expected
        records.clear()
        assert s.feed_run("score + k") == expected + 37
        assert s.backend == "wasm"
    assert seen == [(i, i % 5) for i in range(38)]
    calls = [e for e in s.tape[0] if e[0] == "lookup"]
    assert all(len(json.loads(e[2])) == k + 1 for k, e in enumerate(calls))
    assert len(calls) == 38


@pytest.mark.parametrize("n", [0, 1, 2, 15, 16, 17, 31, 32, 33, 127, 512])
def test_arbitrary_column_and_repeated_subscript(n, monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    code = """net=9
for batch in range(5,0,-2):
    items=fetch(batch*2)
    for y in items:
        net -= (y['rate %']*y['rate %']+1) % -19
net"""
    with Monty() as m, m.checkout() as s:
        result = s.feed_run(code, external_lookup={"fetch": lambda b: [{"rate %": b - k} for k in range(n)]})
        assert result == 9 - sum(((b - k) ** 2 + 1) % -19 for b in (10, 6, 2) for k in range(n))
        assert s.backend == "wasm" and s.feed_run("batch") == 1


def test_last_response_and_target_survive_empty_batch_and_wasix_transition():
    replies = [[{"n": 1, "points": 4}], []]
    with Monty() as m, m.checkout() as s:
        assert (
            s.feed_run(SOURCE, inputs={"count": 2}, external_lookup={"read": lambda k, scale: replies[k]})
            == 11
        )
        assert s.backend == "wasm"
        assert s.feed_run("[scores,info,k,score]") == [[], {"n": 1, "points": 4}, 1, 11]
        assert s.backend == "wasix"


@pytest.mark.parametrize(
    "bad",
    [
        {},
        [{}],
        [3],
        [{"n": True, "points": 1}],
        [{"n": 2**62, "points": 2}],
        [{"n": 1, "points": "unknown"}],
        [{"n": 1, "points": 1.25}],
    ],
)
def test_invalid_reply_or_trap_closes_after_one_failure_without_retry(bad):
    seen = []

    def read(k, scale):
        seen.append(k)
        return bad if k == 1 else [{"n": 1, "points": 3}]

    with Monty() as m, m.checkout() as s:
        with pytest.raises(MontyRuntimeError, match="record"):
            s.feed_run(SOURCE, inputs={"count": 9}, external_lookup={"read": read})
        assert s.backend == "wasm" and seen == [0, 1]
        with pytest.raises(RuntimeError, match="closed"):
            s.feed_run("score")


def test_response_effect_and_cancellation_are_in_order():
    seen = []
    cancel = RpcCancellation()

    def read(k, scale):
        seen.append(k)
        if k == 3:
            cancel.cancel()
        return []

    with Monty() as m, m.checkout(cancel=cancel) as s, pytest.raises(RuntimeError, match="cancel"):
        s.feed_run(SOURCE, inputs={"count": 10}, external_lookup={"read": read})
    assert seen == [0, 1, 2, 3]


def test_no_partial_stream_on_denied_budget():
    seen = []
    with Monty(exchanges=5) as m, m.checkout() as s, pytest.raises(MontyRuntimeError, match="limit"):
        s.feed_run(SOURCE, inputs={"count": 5}, external_lookup={"read": lambda k, scale: seen.append(k)})
    assert seen == []


@pytest.mark.parametrize(
    "code",
    [
        SOURCE.replace("read(k", "read(score"),
        SOURCE.replace("read(k", "read(scores"),
        SOURCE.replace("range(count)", "range(score)"),
        SOURCE.replace("for info", "for scores"),
        SOURCE.replace("info['n']", "info[key]"),
        SOURCE.replace("info['n']", "scores[0]"),
        SOURCE.replace("read(k", "k(k"),
        SOURCE.replace("score = 7", "score = f()"),
        SOURCE.replace("score +=", "score ="),
        SOURCE.replace("scores = read", "scores = info"),
        SOURCE.replace("scores = read", "scores = score"),
    ],
)
def test_dependent_or_ambiguous_code_stays_on_original_path(code):
    from wasmer_rl.compiled import _compile

    assert _compile(code) is None
