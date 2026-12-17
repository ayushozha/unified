"""One agent attempt: an offline Python guest makes numbered charges through the cassette.

Usage: python cassette_agent.py JOURNAL URL COUNT LABEL
Prints the guest's list of effect numbers as JSON. A killed attempt prints nothing.
"""

import json
import os
import sys
from pathlib import Path

from wasmer_rl import WorldConfig
from wasmer_rl.cassette import HttpCassette, HttpOperation
from wasmer_rl.monty import DIGEST, MAX_MESSAGE, PACKAGE

FIXTURES = Path(
    os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files")
)
PROGRAM = """import json
effects=[]
for i in range({count}):
    reply=external_lookup('charge', json.dumps({{'label': {label!r}, 'order': i}}).encode())
    assert reply[:3] == b'200'
    effects.append(json.loads(reply[3:])['effect'])
result=json.dumps(effects).encode()
"""


def sandbox(names):
    manifest = {
        "package_sha256": [DIGEST],
        "commands": ["python"],
        "stdin": True,
        "host_tools": list(names),
        "network": "disabled",
        "workspace": False,
    }
    config = WorldConfig(timeout_ms=60000, output_bytes=MAX_MESSAGE, manifest=json.dumps(manifest))
    return config.sandbox([(FIXTURES / PACKAGE).read_bytes()])


def attempt(journal, url, count, label, *, key_header="Idempotency-Key"):
    with HttpCassette(journal, label.encode()) as cassette, sandbox(["charge"]) as world:
        tools = cassette.tools({"charge": HttpOperation(url, key_header=key_header)})
        report = world.exec_rpc(PROGRAM.format(count=count, label=label), tools=tools, max_calls=count)
        if report["reason"] != "exited":
            raise RuntimeError(report["reason"] + ": " + report["stderr"].decode(errors="replace")[-400:])
        return json.loads(report["result"])


if __name__ == "__main__":
    journal, url, count, label = sys.argv[1:5]
    print(json.dumps(attempt(journal, url, int(count), label)), flush=True)
