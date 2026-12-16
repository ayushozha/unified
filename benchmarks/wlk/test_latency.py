"""Distribution checks run with the system Python or the SDK environment."""

import subprocess
import unittest

import latency
from measure import distribution, step_summary


class LatencyTests(unittest.TestCase):
    def test_original_percentiles_and_new_tails(self):
        row = distribution(i for i in range(10000, 0, -1))
        self.assertEqual(
            [row[k] for k in ("n", "mean", "p50", "p95", "p99")], [10000, 5000.5, 5000, 9500, 9900]
        )
        self.assertEqual(row["hdr_significant_digits"], 3)
        for key, exact in [("p99.9", 9990), ("p99.99", 9999)]:
            self.assertGreaterEqual(row[key], exact)
            self.assertLessEqual(row[key], min(10000, exact * 1.001))

    def test_short_runs(self):
        self.assertIsNone(distribution([2] * 999)["p99.9"])
        self.assertEqual(distribution([2] * 1000)["p99.9"], 2)
        self.assertIsNone(distribution([2] * 9999)["p99.99"])
        self.assertEqual(distribution([2] * 10000)["p99.99"], 2)

    def test_invalid_samples(self):
        for samples in ([], [-1], [True], [1.5], [2**64]):
            with self.subTest(samples=samples), self.assertRaises(ValueError):
                latency.hdr_ns(samples)
        bad = subprocess.run([latency.binary()], check=False, input=b"[null]", capture_output=True)
        self.assertNotEqual(bad.returncode, 0)
        self.assertEqual(bad.stdout, b"")

    def test_all_warm_samples_count_once(self):
        trial = {
            "setup_ns": 400,
            "cold": 10,
            "warm": [1] * 5000,
            "elapsed_ns": 5000,
            "start": (5, 8),
            "live": (9, 12),
        }
        summary = step_summary([trial, trial])
        self.assertEqual(summary["warm_step_ns"]["p99.99"], 1)
        self.assertIsNone(summary["first_step_ns"]["p99.9"])
        self.assertEqual(summary["verified_steps_per_second"], 1e9)
