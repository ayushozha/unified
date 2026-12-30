# AGT-16 · Deduplicate repeated host tool calls

## Current boundary

Private main 81d8d91 has the vendored recorder. The new Python SDK is local work. Its named `exec_rpc` tools in `src/commands/rpc.rs` check the grant before dispatch and before reading a replayed result. A replay tape must already exist and cover the exact sequence of calls. The fixed HTTPS credential broker only supports authorized reads. Neither interface reserves a host action durably before it starts. There is no production or integration ref. This branch starts at 51e9c9ec.

I checked the capability register, agent chapter, long-horizon notes, both the SDK and WLK record indexes, the existing host tools, permissions, recorder, replay tests and credential broker. Targeted searches of Unified pull requests and Linear found no separate AGT-16 implementation. Leave the existing guest policy and replay paths unchanged.

## Decision

Keep the host's existing mapping of granted tool names to callbacks. Bind each handler to one trusted agent identity, operation name and turn. Use exact request bytes and unambiguous length framing in the call digest. Commit the claim to a host-controlled SQLite database before any outbound action and finish it with a bounded byte reply. Keep calls with unknown outcomes blocked, including a crash after dispatch, until an authorized host verifies the original result. Keep agent, turn and destination selection outside guest data. Give the host a stable operation key for providers that accept one.

References are the [SQLite transaction rules](https://sqlite.org/lang_transaction.html), [SQLite durability settings](https://www.sqlite.org/pragma.html#pragma_synchronous), [Python sqlite3 connection management](https://docs.python.org/3/library/sqlite3.html) and [Stripe's idempotency key contract](https://docs.stripe.com/api/idempotent_requests). The library already has Python 3.11 and a bounded tool protocol. No additional service or dependency is needed.

## Checks

Verify fresh and repeated calls through an actual guest, concurrent submissions, missing grants, process exit during the first action, a second process reopening the database, host confirmation, invalid return values and separate turns, agents and tool names. No outside service receives a request. Compare dispatch to the same local handler with and without a durable reservation. Keep host-side lookup costs separate from guest startup.

Local cooperating callers must share a trusted, private database outside the rewindable workspace. The host must protect it and select a different scope after a tenant, destination or operation changes. A journal cannot promise completion for an uncertain external effect. A tamper-evident audit record and dispatch to arbitrary URLs are separate concerns.
