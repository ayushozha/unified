"""Numeric state, model drift and active step accounting for ChronoLab."""

from contextlib import closing

import numpy as np
import pytest
from chronolab_env import ACTIONS, BATCH, CHARGEBACK_DELAY, CREDIT_LIMIT, HORIZON, ChronoLab


def act(env, name):
    return env.step(ACTIONS.index(name))


def check(env):
    assert env.book.db.in_transaction
    assert sum(env.book.balances().values()) == 0
    assert (
        sum(n * cost for _, n, cost in env.book.snapshot()["inventory_lots"]) == env.book.balances()["stock"]
    )
    assert env.stream.turn == env.ticks + 1
    assert env.book.db.execute("SELECT MAX(turn) FROM model_registry").fetchone()[0] == env.stream.turn


@pytest.mark.parametrize(
    "bad",
    [
        {"horizon": 0},
        {"horizon": True},
        {"horizon": HORIZON + 1},
        {"crisis": 0},
        {"defect_shift": -1},
        {"seed": -1},
        {"seed": 2**32},
    ],
)
def test_invalid_configuration(bad):
    with pytest.raises(ValueError):
        ChronoLab(**{"seed": 1, **bad})


def test_invalid_actions_do_not_advance():
    with closing(ChronoLab(1)) as env:
        initial = env.stream.fingerprint()
        for value in (-1, True, np.bool_(True), 1.5, "2", len(ACTIONS)):
            with pytest.raises(ValueError):
                env.step(value)
        assert env.ticks == 0 and env.stream.fingerprint() == initial
        assert env.step(np.int32(0))[-1]["turn"] == 1


def test_every_action_and_truncation():
    with closing(ChronoLab(17, horizon=12, defect_shift=700)) as env:
        assert len(ACTIONS) == len(set(ACTIONS)) == 12
        first = env.equity
        cents = 0
        for action in range(12):
            obs, r, term, trunc, info = env.step(action)
            assert len(obs) == 32 and all(type(x) is float and abs(x) <= 10 for x in obs)
            assert not term and trunc == (action == 11)
            assert info["turn"] == action + 1 and info["applied"]
            cents += round(r * 100)
            assert cents == env.equity - first
            check(env)
        with pytest.raises(RuntimeError):
            env.step(0)
        assert env.ticks == 12


def test_insolvency_is_not_a_time_limit():
    with closing(ChronoLab(3, horizon=1)) as env:
        env.book.post("loss", 1, "expenses", "cash", 200_000)
        assert env.step(0)[2:4] == (True, False)
        with pytest.raises(RuntimeError):
            env.step(0)


def test_payment_limits():
    with closing(ChronoLab(1)) as env:
        for _ in range(5):
            draw = act(env, "borrow")
        assert not draw[-1]["applied"] and env.book.balances()["debt"] == -CREDIT_LIMIT
        for _ in range(7):
            repay = act(env, "repay")
        assert not repay[-1]["applied"] and env.book.balances()["debt"] == 0
        check(env)


def test_invalid_invoice_then_recovered():
    with closing(ChronoLab(14)) as env:
        assert not act(env, "settle")[-1]["applied"]
        assert all(r[-1] is None for r in env.book.snapshot()["orders"])
        act(env, "reconcile")
        assert act(env, "settle")[-1]["applied"]
        assert all(r[-1] == 3 for r in env.book.snapshot()["incidents"])
        check(env)


def test_lagged_charge_against_current_cash():
    with closing(ChronoLab(12, crisis=1)) as env:
        act(env, "relax")
        initial = env.pending[-1]
        assert initial > 0
        for _ in range(CHARGEBACK_DELAY - 1):
            act(env, "observe")
        assert not any(row[0].startswith("claims/") for row in env.book.snapshot()["ledger"])
        act(env, "observe")
        charges = [r for r in env.book.snapshot()["ledger"] if r[0].startswith("claims/")]
        assert len(charges) == 1 and charges[0][-1] == initial and charges[0][1] == 1 + CHARGEBACK_DELAY
        check(env)


def test_clean_and_noisy_futures():
    with closing(ChronoLab(19, crisis=3)) as a, closing(ChronoLab(19, crisis=3)) as b:
        for _ in range(2):
            assert act(a, "observe") == act(b, "observe")
        first = a.stream.classifier.t_
        act(a, "filter")
        act(b, "accept_all")
        assert 0 < a.stream.classifier.t_ - first < BATCH
        assert b.stream.classifier.t_ - first == BATCH
        left, right = a.stream.fingerprint(), b.stream.fingerprint()
        assert left["stream"] == right["stream"] and left["frame"] == right["frame"]
        assert left["model"] != right["model"]
        assert b.pending[-1] > a.pending[-1]


def test_stockout_and_two_full_window_cycles():
    with closing(ChronoLab(12, horizon=HORIZON)) as env:
        for i in range(HORIZON):
            action = {
                0: "filter",
                1: "reconcile",
                2: "settle",
                49: "retrain",
                50: "retrain",
                99: "retrain",
            }.get(i, "observe")
            _, _, term, limit, _ = act(env, action)
            assert not term and limit == (i == HORIZON - 1)
            check(env)
        assert any(ref.startswith("lost/") for ref, *_ in env.book.snapshot()["ledger"])
        assert env.book.balances()["stock"] == 0


def test_frame_and_text_are_equivalent():
    from chronolab_env import STEP_FRAME

    with closing(ChronoLab(7, horizon=12)) as text, closing(ChronoLab(7, horizon=12)) as binary:
        for bad in (b"", b"\x00\x01", b"\xff"):
            with pytest.raises(ValueError):
                binary.step_bytes(bad)
        assert binary.ticks == 0
        for action in range(12):
            obs, reward, done, limit, info = text.step(action)
            data = binary.step_bytes(bytes([action]))
            assert len(data) == 146
            status, turn, cents, r, *vector = STEP_FRAME.unpack(data)
            assert status == int(done) | (int(limit) << 1) | (int(info["applied"]) << 2)
            assert (turn, cents, r, vector) == (action + 1, info["equity_cents"], reward, obs)
        assert text.stream.fingerprint() == binary.stream.fingerprint()
