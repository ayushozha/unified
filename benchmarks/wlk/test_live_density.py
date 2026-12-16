"""Validate the sweep shape and digest checks without launching a guest."""

import unittest
from unittest.mock import patch

import live_density as live


def trials():
    return [
        {
            "workers": workers,
            "worlds": live.WORLDS,
            "verified": live.WORLDS * live.ROUNDS,
            "sha256": "f" * 64,
            "verified_steps_per_second": 100,
            "warm_step_ns": {"p50": 1, "p95": 2, "p99": 3, "p99.9": 4, "p99.99": 5},
            "baseline": [1, 2],
            "active": [[2, 3]] * live.ROUNDS,
            "standby": [2, 2],
            "load_average_before": [1, 2, 3],
            "system_page_activity": {},
            "fork_ns": 42,
            "total_process_seconds": 1,
            "user_cpu_seconds": 1,
            "system_cpu_seconds": 0.5,
        }
        for workers in live.SCHEDULE
    ]


class Sweep(unittest.TestCase):
    def test_incomplete_or_reordered(self):
        rows = trials()
        with self.assertRaises(ValueError):
            live.write_profile(rows[:-1])
        rows[0], rows[1] = rows[1], rows[0]
        with self.assertRaises(ValueError):
            live.write_profile(rows)

    @patch.object(live, "save")
    def test_compare_every_run(self, save):
        rows = trials()
        live.write_profile(rows)
        _, _, _, candidate, checks, _ = save.call_args.args
        self.assertTrue(checks[0]["passed"])
        self.assertEqual(len(candidate["sweep"]), len(live.SCHEDULE))
        rows[-1]["sha256"] = "e" * 64
        live.write_profile(rows)
        self.assertFalse(save.call_args.args[4][0]["passed"])
        rows[-1]["verified"] -= 1
        with self.assertRaises(ValueError):
            live.write_profile(rows)
