# Use offline tools in one workspace

First prepare the [shell utilities and dash](shell.md) and the
[Python web image](web.md) in the same cache. Use a new `agent_image` for
each independent job. Both a Python runner and a shell command runner can
then use the same private files. Outbound networking stays disabled.
Tools can modify each other's files. Only run mutually trusted programs
together, and keep credentials off the guest.

From this directory, write a trusted local application and a JSON batch
through dash. The Python process sends the jobs to FastAPI through ASGI,
then commits the returned totals to SQLite. A failure rolls back the entire
batch, including when a total falls outside the signed 64-bit SQLite integer range. A later invocation can open the same database while this context
remains open.

```python
import json
import os
from pathlib import Path
from wasix_image import agent_image

with agent_image(os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as (guest, run):
    jobs = [{"label": "hello", "values": [3, 8]}]
    for path, data in [("guest_web.py", Path("guest_web.py").read_bytes()),
                       ("jobs.json", json.dumps(jobs).encode())]:
        reply = guest.exec("dash", "-ec", 'cat > "$1"', "copy", path, stdin=data)
        assert reply["reason"] == "exited" and reply["code"] == 0
        assert not reply["stderr"] and not reply["stderr_truncated"]
    assert run(Path("guest_tools.py").read_text()) == b"1\n"
    assert run("import sqlite3; print(sqlite3.connect('totals.db').execute('select total from results').fetchone()[0])") == b"11\n"
```

Pass filenames as positional arguments and contents as bytes on stdin.
The example appends each successful batch exactly as supplied. Repeating a
successful batch adds the rows again. Closing the sandbox discards the
workspace. This example provides no external API access or durable replay.

Run `python -I -B -m pytest -p no:cacheprovider test_tools_image.py` here.
Run `python3 benchmarks/wlk/wasix_tools.py` from the repository root for
individual and grouped transaction timings.
