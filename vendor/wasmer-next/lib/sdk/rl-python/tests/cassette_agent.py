"""One agent attempt: an offline Python guest makes numbered charges through the cassette.

Usage: python cassette_agent.py JOURNAL URL COUNT LABEL
Prints the guest's list of effect numbers as JSON. A killed attempt prints nothing.
"""

import json
import os
import sys
from contextlib import ExitStack
from pathlib import Path

from wasmer_rl import WorldConfig
from wasmer_rl.cassette import HttpCassette, HttpOperation, OutcomeUnknown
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


def attempt(journal, url, count, label, *, key_header="Idempotency-Key", standby=False):
    """Run the agent once.

    The journal opens on the guest's first call. A standby therefore boots its guest,
    reports ready and then waits inside that call until the current owner exits.
    """
    operation = HttpOperation(url, key_header=key_header)
    state = {}
    with sandbox(["charge"]) as world, ExitStack() as stack:

        def charge(request):
            if "tool" not in state:
                if standby:
                    print("ready", flush=True)
                state["cassette"] = stack.enter_context(HttpCassette(journal, label.encode(), wait=standby))
                state["tool"] = state["cassette"].tools({"charge": operation})["charge"]
            return state["tool"](request)

        report = world.exec_rpc(
            PROGRAM.format(count=count, label=label), tools={"charge": charge}, max_calls=count
        )
        if report["reason"] != "exited":
            if "cassette" in state and state["cassette"].pending():
                raise OutcomeUnknown(f"interrupted calls need a host decision: {state['cassette'].pending()}")
            raise RuntimeError(report["reason"] + ": " + report["stderr"].decode(errors="replace")[-400:])
        return json.loads(report["result"])


if __name__ == "__main__":
    journal, url, count, label = sys.argv[1:5]
    standby = sys.argv[5:] == ["standby"]
    print(json.dumps(attempt(journal, url, int(count), label, standby=standby)), flush=True)
