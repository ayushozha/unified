# SQLAlchemy on WASIX

Follow the [offline image guide](README.md) for the Python wheel and
`WASMER_TEST_FILES`. Run from the SDK's `images` directory with a writable
`WASMER_RL_WHEELS` cache.

```sh
python wheels.py database "$WASMER_RL_WHEELS"
python -I -B -m pytest -q -p no:cacheprovider test_database_image.py
```

The database bundle pins SQLAlchemy 2.1.10 and typing-extensions 4.16.0.
It uses the public Python package 3.13.20 with CPython 3.13.15 and
SQLite 3.53.3. The preparation command also fetches that WebC by digest.
Set `WASMER_TEST_FILES` to the pinned fixture tree for its Bash and
coreutils dependencies. All runtime files are checked before launch.
The earlier 3.13.5 package failed with an indirect call type mismatch
during ordinary SQLAlchemy execution. Raw SQLite queries alone did not
catch the problem.

```python
import json
import os
from pathlib import Path
from wasix_image import python_image

code = Path("guest_database.py").read_text()
rows = [{"id": 1, "value": "observation"}]
with python_image("database", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    assert json.loads(run(code, json.dumps(rows).encode())) == rows
    assert json.loads(run(code, b"[]")) == rows
```

Each request starts a guest process. Rows are inserted within one ORM
transaction. An empty list reads the current rows. A duplicate primary
key aborts the whole transaction. The file persists inside this workspace
until the context closes. Use small inputs and results that fit the
sandbox's output cap. A timeout or lost response after commit does not
prove that the database rolled back. Read the rows before retrying.

The example covers synchronous access to a single private database.
It does not provide concurrent writer coordination or disk persistence
after closing the sandbox.
