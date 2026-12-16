# pytest and Hypothesis inside WASIX

From the [image directory](README.md), prepare the fixture tree and the
installed SDK. Fetch the seven pinned wheels and Python 3.13.20 WebC once.
This version of Hypothesis publishes a pure Python wheel suitable for WASIX.

```sh
python wheels.py testing "$WASMER_RL_WHEELS"
python -I -B -m pytest -q -p no:cacheprovider test_testing_image.py
```

Send a UTF-8 test module of at most 256 KiB to a fresh guest interpreter.
The following example runs in the host SDK.

```python
import json
import os
from pathlib import Path
from wasix_image import python_image

suite = b"""
from hypothesis import given, strategies as st

@given(st.integers())
def test_reverse(n):
    assert -(-n) == n
"""
with python_image("testing", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    report = json.loads(run(Path("guest_pytest.py").read_text(), suite))
assert report["complete"] and report["passed"] == 1
```

Check `complete`. A successful interpreter exit alone can mean an empty
suite, skip, failing case or collection error. The JSON result includes
pytest's exit code, collected item count, pass, fail, skip and error counts
and up to four diagnostics. Treat a timeout or truncated response as a
failed run. A property is a single collected test even when Hypothesis
supplies many examples.

The runner uses pytest's importlib mode for virtual paths. The native
fault handler cannot use a signal descriptor in this guest. The terminal
and cache plugins are unnecessary for JSON reports. Automatic external
plugin loading is off. Hypothesis is loaded explicitly with deterministic
generation, no persistent example database and no per-example wall limit.
The sandbox deadline still applies to the complete invocation.

Use separate sandboxes for independent submissions. A test module can
change guest files or interfere with its in-process judge. Keep trusted
evaluation logic outside the submitting interpreter when scoring
adversarial code. This runner reports ordinary test outcomes.
