# Grouped totals in a Python guest

Prepare the [SDK and fixtures](README.md), then run these commands in this directory.
The first command verifies or downloads the pinned files. Both engines run offline.

```sh
python wheels.py analytics "$WASMER_RL_WHEELS"
python -I -B -m pytest -p no:cacheprovider test_analytics_image.py
```

Send a JSON array of pairs. Each pair has a text label and an integer or null.
Both engines group the labels in order, count non-null values and return the
total. An all-null group has count and total zero. To avoid overflow in the
pandas sum, the sum of absolute values in the batch must fit a signed 64-bit
integer. The check deliberately rejects some batches whose positive and
negative values would cancel. Parse large integer results with an exact
integer parser.

```python
import json
import os
from pathlib import Path
from wasix_image import python_image

source = Path("guest_analytics.py").read_text()
data = [["x", 5], ["y", None], ["x", -2]]
with python_image("analytics", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"],
                  timeout_ms=240_000) as run:
    assert json.loads(run(source, json.dumps(data).encode())) == [["x", 2, 3], ["y", 0, 0]]
```

The [pandas](https://pandas.pydata.org/docs/user_guide/groupby.html) calculation
uses nullable integers. [DuckDB](https://duckdb.org/docs/stable/clients/python/overview)
registers the same frame as a temporary view in a one-thread, in-memory connection
with external access disabled. Labels are data. The query text stays fixed.
The script checks both answers before returning a result.

Cold compilation and import of native WASIX modules can take minutes on a
development build. Run `python3 benchmarks/wlk/wasix_analytics.py` from the
repository root for the time spent aggregating data after those imports. The
shallow-copy test covers pandas copy-on-write in one process. VM checkpoint
isolation has separate tests.
