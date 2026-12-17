"""Check schedule, counting and the original unpaced API without starting any VMs."""

import os
import unittest
from unittest.mock import patch

import arrival_latency as stream
import live_density


def trial(rate):
    n = stream.WORLDS * stream.ROUNDS
    sample = dict(n=n, p50=1, p95=2, p99=3, **{"p99.9": 4, "p99.99": 5}, max=6)
    return {
        "worlds": stream.WORLDS,
        "workers": stream.WORKERS,
        "verified": n,
        "wall_ns": [n * 10**9 // rate],
        "sha256": "c" * 64,
        "warm_step_ns": sample.copy(),
        "arrivals": {
            "per_second": rate,
            "wait": sample.copy(),
            "response": sample.copy(),
            "service_ns": n * 3,
            "wait_ns": n * 3,
            "response_ns": n * 6,
            "misses": [{"limit_ms": ms, "over": 0} for ms in stream.LIMITS_MS],
        },
    }


class ArrivalTest(unittest.TestCase):
    def test_reject_invalid_rate_before_build_or_launch(self):
        for rate in (0, -1, True, 0.2, 1 << 32):
            with self.subTest(rate), self.assertRaises(ValueError):
                live_density.trial(None, 1, arrivals=rate)

    @patch.object(live_density, "pressure", return_value={})
    @patch.object(live_density.subprocess, "run", side_effect=RuntimeError("before launch"))
    def test_unpaced_trial_ignores_environment(self, launch, _pressure):
        key = "UNIFIED_ARRIVALS_PER_SECOND"
        with patch.dict(os.environ, {key: "900"}):
            with self.assertRaisesRegex(RuntimeError, "before launch"):
                live_density.trial("test", 1)
            self.assertNotIn(key, launch.call_args.kwargs["env"])
            with self.assertRaisesRegex(RuntimeError, "before launch"):
                live_density.trial("test", 1, arrivals=71)
            self.assertEqual(launch.call_args.kwargs["env"][key], "71")

    def test_incomplete_or_inconsistent_timings(self):
        for corrupt in (
            lambda x: x.update(verified=1),
            lambda x: x.update(wall_ns=[2]),
            lambda x: x["arrivals"].update(per_second=1780),
            lambda x: x["arrivals"].update(service_ns=2),
            lambda x: x["arrivals"]["response"].update(n=1),
            lambda x: x["arrivals"]["response"].update(p50=3),
            lambda x: x["arrivals"]["wait"].update(max=19),
            lambda x: x["arrivals"]["misses"].pop(),
            lambda x: x["arrivals"]["misses"][1].update(over=10),
            lambda x: x["arrivals"]["misses"][0].update(over=10),
        ):
            d = trial(100)
            corrupt(d)
            with self.subTest(corrupt), self.assertRaises(ValueError):
                stream.validate(d, 100)

    @patch.object(stream, "save")
    def test_keep_all_three_runs_per_rate_and_compare_digests(self, save):
        rows = [trial(rate) for rate in stream.ORDER]
        stream.profile(rows)
        _, _, before, after, checks, _ = save.call_args.args
        for r, group in zip(stream.RATES, [before, *after["intermediate"], after], strict=True):
            self.assertEqual(r, group["arrivals_per_second"])
            self.assertEqual(len(group["trials"]), 3)
        self.assertTrue(all(c["passed"] for c in checks))
        rows[-2]["sha256"] = "d" * 64
        stream.profile(rows)
        self.assertFalse(save.call_args.args[4][0]["passed"])
        with self.assertRaises(ValueError):
            stream.profile(rows[1:])
        rows[0], rows[1] = rows[1], rows[0]
        with self.assertRaises(ValueError):
            stream.profile(rows)
