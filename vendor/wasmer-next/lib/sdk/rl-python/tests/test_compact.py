"""Compact mode is a separate Wasm guest with a strict checkout lifetime."""

import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from wasmer_rl import RpcCancellation
from wasmer_rl.compiled import Monty
from wasmer_rl.monty import MontyRuntimeError


@pytest.fixture(scope="module")
def image():
    path = os.environ.get("WASMER_RL_COMPACT")
    if not path:
        pytest.skip("set WASMER_RL_COMPACT to the locally built compact Wasm")
    return Path(path).read_bytes()


def test_only_bounded_wasm_guest_bytes():
    for bad in (b"garbage", b"\0asm\1\0\0\0", b"", True, 9, "server.wasm"):
        with pytest.raises(ValueError):
            Monty(compact=bad)


def test_typed_inputs_and_locals_cross_once(image, monkeypatch):
    monkeypatch.delenv("WASMER_TEST_FILES", raising=False)
    seen = []
    with Monty(compact=image) as pool, pool.checkout() as s:
        assert s.feed_run("bias=5\nbias") == 5
        assert s.backend == "wasm"
        assert s.feed_run("def add(a):\n    return a + bias") is None
        assert s.backend == "compact"
        items = [{"n": 3}, {"n": 13}]
        assert s.feed_run("items=[add(row['n']) for row in rows]\nitems", inputs={"rows": items}) == [8, 18]
        items.clear()
        assert s.feed_run("sum(items)") == 26
        assert (
            s.feed_run(
                "print('first')\nprint('next')\nrows[1]['n']", print_callback=lambda *a: seen.append(a)
            )
            == 13
        )
        assert seen == [("stdout", "first\nnext\n")]
    assert s.tape[1] is None
    assert sum(x[0] == "compact" for x in s.tape[0]) == 4


def test_json_text_is_data(image):
    text = "hello'\nraise Exception('bad')\n#"
    with Monty(compact=image) as pool, pool.checkout() as s:
        assert s.feed_run("payload", inputs={"payload": {"text": text, "flag": True, "absent": None}}) == {
            "text": text,
            "flag": True,
            "absent": None,
        }


def test_pristine_checkouts_and_interleaving(image):
    with Monty(compact=image) as pool:
        with pool.checkout() as left, pool.checkout() as right:
            for sess, n in ((left, 3), (right, 9)):
                sess.feed_run("numbers=[seed]", inputs={"seed": n})
            for k in range(20):
                for sess, n in ((left, 3), (right, 9)):
                    assert sess.feed_run("numbers.append(seed)\nsum(numbers)") == n * (k + 2)
        with pool.checkout() as new, pytest.raises(MontyRuntimeError):
            new.feed_run("len(numbers)")


def test_reuse_with_independent_threads(image):
    with Monty(compact=image) as pool:

        def work(n):
            with pool.checkout() as s:
                s.feed_run("x=[n]", inputs={"n": n})
                return s.feed_run("sum(x)")

        with ThreadPoolExecutor(max_workers=4) as executor:
            assert list(executor.map(work, range(32))) == list(range(32))


@pytest.mark.parametrize(
    "code",
    [
        "while True:\n    pass",
        "raise ValueError('secret')",
        "print('x'*66000)",
        "'x'*66000",
        "open('/not/a/file')",
        "import os\nos.listdir('.')",
    ],
)
def test_failed_or_timed_out_guest_is_discarded(image, code):
    with Monty(compact=image) as pool:
        with pool.checkout() as bad:
            with pytest.raises((MontyRuntimeError, TimeoutError)) as error:
                bad.feed_run(code)
            assert "secret" not in str(error.value)
            with pytest.raises(RuntimeError, match="closed"):
                bad.feed_run("3")
        with pool.checkout() as fresh:
            assert fresh.feed_run("sum([1,2])") == 3


def test_tool_grant_cannot_be_replayed_after_compact_entry(image):
    seen = []
    with Monty(compact=image) as pool, pool.checkout() as s:
        s.feed_run("call(9)", external_lookup={"call": seen.append})
        s.feed_run("values=[10]")
        with pytest.raises(MontyRuntimeError, match="external"):
            s.feed_run("call(values[0])", external_lookup={"call": seen.append})
    assert seen == [9]


def test_cancelled_session_and_credit_bound(image):
    cancel = RpcCancellation()
    with Monty(compact=image, exchanges=2) as pool:
        with pool.checkout(cancel=cancel) as s:
            s.feed_run("x=[]")
            cancel.cancel()
            with pytest.raises(RuntimeError, match="cancel"):
                s.feed_run("len(x)")
        with pool.checkout() as s:
            s.feed_run("x=[]")
            assert s.feed_run("len(x)") == 0
            with pytest.raises(MontyRuntimeError, match="limit"):
                s.feed_run("len(x)")


def test_invalid_encoding_or_duplicate_expression_cannot_fall_through(image):
    with Monty(compact=image) as pool, pool.checkout() as s:
        s.feed_run("x=[]")
        with pytest.raises((SyntaxError, ValueError)):
            s.feed_run("print(11)\0print(22)")
        assert s.feed_run("x.append(1)") is None
        assert s.feed_run("len(x)") == 1


def test_separators_newlines_and_nul_are_not_truncated(image):
    output = []
    with Monty(compact=image) as pool, pool.checkout() as s:
        assert s.feed_run("z=[]\r\nx=2\r\n(x\r\n +3)") == 5
        assert s.feed_run("word='hé'; (len(word) + 2)") == 4
        assert (
            s.feed_run(
                "print('x\\x00y', 27, sep='|', end='!')", print_callback=lambda _, text: output.append(text)
            )
            is None
        )
        assert output == ["x\x00y|27!"]


@pytest.mark.parametrize("code", ["(1<<62)*2", "(1<<62)+(1<<62)", "(-(1<<62)-(1<<62))-1"])
def test_compact_checked_arithmetic_trap_is_terminal(image, code):
    with Monty(compact=image) as pool, pool.checkout() as s:
        s.feed_run("import json")
        with pytest.raises(MontyRuntimeError, match="guest failed"):
            s.feed_run(code)
        with pytest.raises(RuntimeError, match="closed"):
            s.feed_run("print(3)")


def test_post_call_cancellation_and_trace_limit_keep_error_type(image):
    from wasmer_rl.monty import MessageLimitError

    with Monty(compact=image) as pool:
        with pool.checkout() as s:
            s.feed_run("x=[]")
            s._bytes = 1
            with pytest.raises(MontyRuntimeError, match="recording limit"):
                s.feed_run("x.append(3)")
        cancel = RpcCancellation()
        with pool.checkout(cancel=cancel) as s:
            s.feed_run("data=[]")
            channel = s._channel

            class Interrupted:
                def send(self, *args):
                    result = channel.send(*args)
                    cancel.cancel()
                    return result

            s._channel = Interrupted()
            with pytest.raises(RuntimeError, match="cancelled"):
                s.feed_run("data.append(4)")

        with pool.checkout() as s:
            s.feed_run("x=[]")
            with pytest.raises(TypeError):
                s.feed_run("print(1)", print_callback=False)
            with pytest.raises(MessageLimitError):
                s.feed_run("'" + ("😀" * 6200) + "'")
