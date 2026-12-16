# Live Python tool calls and replay

Use an offline Python WebC whose SHA-256 you already trust. A guest sends one request at a time. A named host function receives bytes and must return bytes. The guest assigns its final bytes to `result`. It can call a tool again with the first answer. The host provides the functions separately from the guest program.

```python
import hashlib
import os
from pathlib import Path

from wasmer_rl import WorldConfig

path = Path(os.environ["WASMER_TEST_FILES"]) / "examples/python--python@3.13.5.webc"
package = path.read_bytes()
if hashlib.sha256(package).hexdigest() != "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab":
    raise ValueError("unexpected guest package")

calls = []

def reverse(data):
    calls.append(data)
    return data[::-1]

program = "result = external_lookup('reverse', b'hello')"
with WorldConfig(timeout_ms=45000).sandbox([package]) as world:
    live = world.exec_rpc(program, tools={"reverse": reverse})
    assert live["reason"] == "exited" and live["result"] == b"olleh"
    replay = world.exec_rpc(program, replay=live["tape"])
    assert replay == live and calls == [b"hello"]
```

A manifest must allow the Python archive, the `python` command, stdin and the exact `host_tools` names. If you used an earlier restricted manifest for tool calls, add this list before upgrading. All live bindings are checked before launch. A guest requesting an ungranted name receives no reply, even on replay. Every function in `tools` is a capability granted to the entire guest. Validate arguments and limit work in each function. Never include credentials in a tool result. Provide a deadline for any external service inside the function. A blocking host function cannot be interrupted by the guest timeout. No host network call is required by this example.

The protocol reserves stdin and stdout. Ordinary guest prints go to the captured `stderr` stream. Check `stderr_truncated`, the exit `code` and `reason`. An unsuccessful command has `result=None`. A missing tool raises `NameError` inside the guest. A host error, a non-byte return or a reply over budget raises a generic `RuntimeError` there. Host exception details stay on the host.

Source is limited to 65,536 UTF-8 bytes. Tool names are nonempty and at most 128 UTF-8 bytes. Neither accepts a zero byte. Arguments, replies and the final result are each limited to the smaller of 65,536 bytes and the configured output limit. `max_calls` defaults to 32 and accepts 0 through 64. Unknown names and failed requests count toward that limit.

Save the returned tape even on failure. A live call may already have caused a side effect. Never automatically retry a failed run. Replay takes no provider map. It checks each name and argument digest in sequence and rejects extra or missing calls. Replay verifies calls only. Guest state, clocks, logs and output can vary. Protect recordings as private data. They store names, request digests and reply bytes, and provide no sender authentication. Only use recordings you trust.

Install a release wheel, set `WASMER_TEST_FILES` to the pinned fixtures directory and run `python -m pytest tests/test_rpc.py` here. On macOS run `python benchmarks/wlk/python_rpc.py` from the repository root to compare live and replay calls.

## Stop one guest from another thread

Create `stop = wasmer_rl.RpcCancellation()` and pass `cancel=stop` to `exec_rpc` or to the Monty pool's `checkout`. Calling `stop.cancel()` sets `stop.cancelled` permanently. Calls which observe the signal before launch raise `RuntimeError`. An interrupted exchange returns `reason="cancelled"`, no result and its recording. A completed command can win a race with a stop request. Create a fresh token for unrelated commands.

A synchronous Python callback cannot be preempted. Arrange cancellation or a timeout in the host function too. Monty checkouts must still exit their context manager so an idle worker waiting for another feed can finish. Replay a trusted tape to inspect previously completed calls without repeating them.
