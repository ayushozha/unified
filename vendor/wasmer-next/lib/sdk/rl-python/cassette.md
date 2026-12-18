# Durable HTTP calls for agents that crash and restart

`wasmer_rl.cassette` records every outbound HTTP call a guest makes through a host tool. If the host process dies and the agent runs again, each call it already made gets its recorded reply back and nothing is sent. The first call the journal has not seen goes to the network as normal.

```python
import json
from wasmer_rl import WorldConfig
from wasmer_rl.cassette import HttpCassette, HttpOperation

charge = HttpOperation("https://api.example.test/v1/charges", credential=load_token)
program = "result = external_lookup('charge', b'{\"amount\": 500}')"

with HttpCassette("agent-42.journal", b"agent-42") as cassette, config.sandbox([package]) as world:
    report = world.exec_rpc(program, tools=cassette.tools({"charge": charge}))
    status, body = int(report["result"][:3]), report["result"][3:]
```

Run exactly this again after a crash and the provider receives no second request. `config` needs a manifest that grants `python`, stdin and the `charge` host tool, as in [rpc.md](rpc.md).

## How it decides

Each call gets a key: SHA-256 over the scope, its position in the attempt, the tool name and the request bytes. The key goes to the provider in the `Idempotency-Key` header.

| Journal state at this position | What happens |
| --- | --- |
| Reply recorded, same key | The recorded reply is returned. Nothing is sent. |
| Reply recorded, different key | Refused. The agent did something different from last time. |
| Interrupted call, provider honours keys | Sent again with the same key, so the provider returns its first result. |
| Interrupted call, `key_header=None` | Refused with `OutcomeUnknown` until the host checks the provider and calls `resolve(turn, reply)`. |
| Nothing recorded | Sent once, then the reply is written and fsynced before the guest sees it. |

For a provider without idempotency keys the journal also writes a durable intent before sending. That is how it knows a call might have happened.

## Rules

- One process owns a journal at a time. A second open fails. `HttpCassette(..., wait=True)` blocks until the owner exits instead; the kernel releases the lock the moment that process dies, so a booted standby can take over at once.
- Each `tools()` call starts a new attempt at turn 0, or at `first_turn`. Several commands in one agent need different `first_turn` values that stay the same across restarts.
- The guest sends only the request body. The host fixes the method and URL. HTTPS is required except to a loopback address. Redirects are not followed. Requests and replies are limited to 65,536 bytes. The guest receives the three-digit status code followed by the body.
- Any HTTP response is recorded, including errors. Retrying is the agent's decision and makes a new call with a new key.
- A journal holds reply bodies in the clear. Keep it private (it is created with mode 0600), outside rewindable guest storage, and never share it between tenants. The journal is not tamper-evident; it detects torn writes and accidental damage only.
- Writes use `fsync`. On macOS pass `full_sync=True` to use `F_FULLFSYNC`, which also flushes the drive cache.

`call_key(scope, turn, name, request)` is public so other tools (AGT-16) can use the same key.

Run `python -m pytest tests/test_cassette.py` here with `WASMER_TEST_FILES` set. From the repository root, `python benchmarks/wlk/http_cassette.py` compares this path with Temporal, Restate and DBOS on the same loopback provider.
