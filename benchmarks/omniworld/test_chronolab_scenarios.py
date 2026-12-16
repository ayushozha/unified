"""Coverage of held-out groups and incidents in the actual streaming environment."""

import random
from collections import Counter
from contextlib import closing

import numpy as np
import pytest
from chronolab_env import ACTIONS, BATCH, CHARGEBACK_DELAY, ChronoLab
from chronolab_ledger import ORDER_LAYOUTS
from chronolab_scenarios import SERVICES, SIZES, TIERS, scenario


@pytest.mark.parametrize("split,count", [("train", 240), ("evaluation", 200)])
def test_complete_reproducible_split(split, count):
    before = random.getstate()
    cases = [scenario(split, i) for i in range(count)]
    assert random.getstate() == before
    assert SIZES[split] == count
    assert len(set(cases)) == count
    assert Counter(c.tier for c in cases) == dict.fromkeys(TIERS, count // 4)
    assert cases == [scenario(split, i) for i in reversed(range(count))][::-1]
    assert sum(c.service is not None for c in cases) == count // 2
    for tier in ("service", "compound"):
        assert {c.service for c in cases if c.tier == tier} == set(SERVICES)
    for case in cases:
        assert 4 <= case.horizon <= 8
        assert 0 <= case.seed < 2**32
        assert 1 <= case.crisis <= case.horizon
        if case.tier in ("compound", "reports"):
            assert case.dispute_bps > 0 and case.crisis + CHARGEBACK_DELAY <= case.horizon
        else:
            assert case.dispute_bps == 0
        assert (case.defect_shift > 0) == (case.service is not None)
        assert set(case.settings()) == {
            "seed",
            "layout",
            "horizon",
            "crisis",
            "dispute_bps",
            "defect_shift",
            "damaged",
        }


def test_no_overlap_in_templates_schemas_seeds_or_nonzero_parameters():
    train, evaluation = ([scenario(split, n) for n in range(size)] for split, size in SIZES.items())
    for key in ("layout", "variant", "seed", "crisis", "dispute_bps", "defect_shift"):
        left, right = ({getattr(c, key) for c in cases} for cases in (train, evaluation))
        assert not (left & right) - {0}
    for tier in TIERS:
        assert max(c.horizon for c in train if c.tier == tier) < min(
            c.horizon for c in evaluation if c.tier == tier
        )


@pytest.mark.parametrize(
    "split,index",
    [
        ("test", 0),
        ("train", False),
        ("train", -1),
        ("train", 240),
        ("evaluation", 200),
        ("evaluation", 1.0),
        ([], 0),
    ],
)
def test_bad_address(split, index):
    with pytest.raises(ValueError):
        scenario(split, index)


@pytest.mark.parametrize("bps", [True, 0.5, -1, 10_001])
def test_reject_invalid_rate(bps):
    with pytest.raises(ValueError, match="dispute"):
        ChronoLab(8, dispute_bps=bps)


@pytest.mark.parametrize("split", ["train", "evaluation"])
@pytest.mark.parametrize("index", range(8))
def test_live_episodes(split, index):
    case = scenario(split, index)
    with closing(ChronoLab(**case.settings())) as env:
        table = env.book.db.execute("PRAGMA table_info(orders)").fetchall()
        assert tuple(col[1] for col in table[2:5]) == ORDER_LAYOUTS[case.layout]
        assert env.book.reconcile() == int(case.settings()["damaged"])
        assert not env.stream.frame.disputed.any()
        for turn in range(1, case.horizon + 1):
            transition = env.step(ACTIONS.index("settle" if turn == 1 else "filter"))
            assert transition[2:4] == (False, turn == case.horizon)
            data = env.stream.frame.iloc[turn * BATCH : (turn + 1) * BATCH]
            shifted = turn >= case.crisis
            assert bool(data.disputed.any()) == (shifted and case.dispute_bps > 0)
            delta = case.defect_shift if shifted else 0
            assert data.supplier_defect_ppm.between(1 + delta, 2199 + delta).all()
        assert env.book.db.in_transaction
        assert sum(env.book.balances().values()) == 0


def test_change_only_regime_on_identical_data():
    with (
        closing(ChronoLab(11, crisis=2, dispute_bps=0)) as a,
        closing(ChronoLab(11, crisis=2, dispute_bps=10_000, defect_shift=850)) as b,
    ):
        assert a.step(0) == b.step(0)
        a.step(0)
        b.step(0)
        assert not a.stream.frame.disputed.any()
        assert b.stream.frame.disputed.sum() == BATCH
        assert b.stream.rng.bit_generator.state == a.stream.rng.bit_generator.state
        diff = b.stream.frame.supplier_defect_ppm - a.stream.frame.supplier_defect_ppm
        assert np.count_nonzero(diff) == BATCH and diff.sum() == BATCH * 850
        assert a.stream.fingerprint()["model"] != b.stream.fingerprint()["model"]


def test_same_case_after_an_unrelated_episode():
    import json

    from scenario_probe import run_scenario

    first = json.dumps(scenario("train", 3).settings()).encode()
    second = json.dumps(scenario("evaluation", 7).settings()).encode()
    expected = run_scenario(first)
    assert len(expected) == 32
    assert run_scenario(second) != expected
    assert run_scenario(first) == expected
