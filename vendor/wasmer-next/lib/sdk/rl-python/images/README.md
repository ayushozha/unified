# Offline Python images

See [Transfer an offline image](OfflineMirror.md) to package pinned wheels, runtime fixtures and optional command archives for another host.

Use the [installed Python SDK](../README.md) with the repository's pinned
`wasmer-test-files` fixture tree and an empty directory for wheel downloads.
Run these commands from the `images` directory. Set `WASMER_TEST_FILES` to the
fixture root. It must contain `examples/python--python@3.13.5.webc`. The
package version is 3.13.5. Its embedded interpreter reports CPython 3.13.0.

```sh
export WASMER_RL_WHEELS="$(mktemp -d)"
python wheels.py math "$WASMER_RL_WHEELS"
python -I -B -m pytest -q -p no:cacheprovider test_math_image.py
```

Only the preparation command downloads data. It fetches pinned universal
wheels from PyPI and checks both length and SHA-256. Copy the resulting
directory and the pinned WebC to an offline runner if needed. The image
loader checks the same files again, then passes the wheels to guest Python
over stdin. Python imports the archives from a private workspace. The
sandbox has no network, host mounts or inherited environment. Treat wheel
manifests, the Python archive and runner source as trusted inputs. Use a
new context for every independent workload. Separate invocations within
one context share files but start fresh interpreters.

## Exact polynomial grading

Supply one JSON list of 1 to 128 pairs. Each pair needs a reference and
an answer. Keep the full input within 128 KiB. One interpreter imports
SymPy and mpmath once for a batch. The following example runs on the host
with the installed SDK, from this directory.

```python
import json
import os
from pathlib import Path
from wasix_image import python_image

rows = [{"reference": "(x+1)**2", "answer": "x*x+2*x+1"}]
with python_image("math", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    grades = json.loads(run(Path("grade_math.py").read_text(), json.dumps(rows).encode()))
assert grades == [{"status": "graded", "reward": 1}]
```

Supported expressions are polynomials in `x` with rational coefficients.
Use integers, parentheses, signs, addition, subtraction, multiplication,
nonnegative integer powers and division by nonzero constants. A polynomial
in a denominator is rejected even if a factor would cancel. The checker
caps each expression at 256 characters, 64 syntax nodes, degree 32 and
1,024 bits per numerator or denominator. It constructs terms directly.
It never evaluates an answer as code.

A correct answer earns 1. A wrong answer earns 0. An unsupported answer
earns 0 with status `invalid_answer`. An unsupported reference produces
`invalid_reference` and a null reward, so the caller can exclude that task.
A malformed batch, process error, deadline or truncated result fails the
whole call. No success is inferred from partial output.
