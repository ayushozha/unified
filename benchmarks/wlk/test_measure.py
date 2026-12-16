"""The system Python 3.9 and the SDK Python should emit the same record format."""

import datetime
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import measure


class RecordTests(unittest.TestCase):
    def test_capability_references_and_time(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(measure, "ROOT", Path(tmp)):
            dest = Path(tmp) / "records" / "unit"
            dest.mkdir(parents=True)
            for inputs, expected in [(None, ["unit"]), ("one", ["one"]), (("one", "two"), ["one", "two"])]:
                with self.subTest(inputs=inputs):
                    measure.save(
                        "unit", Path(tmp) / "bench.py", {}, {}, [{"passed": True}], "unit", capability=inputs
                    )
                    data = json.loads((dest / "02-experiment-and-benchmark.json").read_text())
                    self.assertEqual(data["capability_ids"], expected)
                    self.assertEqual(data["verdict"], "PASS")
                    datetime.datetime.strptime(data["timestamp_utc"], "%Y-%m-%dT%H:%M:%SZ")
