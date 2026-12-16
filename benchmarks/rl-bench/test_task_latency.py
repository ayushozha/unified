import unittest

from task_latency import measured_ms, worker_latencies


class MeasuredTasks(unittest.TestCase):
    def test_pool_by_task(self):
        samples = [
            {"tasks_measured": 9999, "latencies_ms": [0.000010] * 9999},
            {"tasks_measured": 1, "latencies_ms": [7.5]},
        ]
        report = worker_latencies(samples, 10_000)
        self.assertEqual(report["p99.99"], 10)
        self.assertEqual(report["p99.9"], 10)
        self.assertEqual(report["max"], 7_500_000)
        self.assertEqual(report, worker_latencies(reversed(samples), 10_000))

    def test_projection_is_not_a_sample(self):
        report = measured_ms([0.0] * 512, 512)
        self.assertEqual(report["n"], 512)
        self.assertIsNone(report["p99.9"])
        self.assertIsNone(report["p99.99"])
        self.assertEqual(report["p99"], 0)

    def test_measurement_count(self):
        with self.assertRaises(ValueError):
            worker_latencies([{"tasks_measured": 2, "latencies_ms": [0.1]}], 1)
        with self.assertRaises(ValueError):
            worker_latencies([{"tasks_measured": 1, "latencies_ms": [0.1]}], 2)
        with self.assertRaises(ValueError):
            worker_latencies([], 0)

    def test_durations(self):
        for dt in [-0.0000001, True, float("inf"), float("nan"), "4", 2**64, None]:
            with self.subTest(dt=dt), self.assertRaises(ValueError):
                measured_ms([dt], 1)
        self.assertEqual(measured_ms([0.0000016], 1)["max"], 2)
