# AGT-22 · Durable HTTP cassette and idempotency gateway

## Problem

A long-running agent that crashes and restarts re-executes its code. Memory, files and SQLite can be rewound or restored, but an HTTP request that already charged a card or sent an email cannot. AGT-22 must record each outbound HTTP call durably, and on recovery return the recorded reply instead of sending the request again. This is the HTTP part of BENCH-09 (Temporal, Restate, DBOS).

## What already exists (checked on base `56c0e45f`)

I read the capability register, `knowledge-base/domains/07-long-horizon-agents.md`, memory cards mem-017, mem-018, mem-035, mem-051, mem-059, mem-061 and mem-064, and these files:

- `vendor/wasmer-next/lib/sdk/rl-python/src/commands/rpc.rs::Exchange::pump` and `::execute` (RL-23). The guest calls `external_lookup(name, bytes)`. The host runs a named Python callable. Every call goes into an in-memory `wlk_record::Recorder` tape, which is returned only when the command ends. Replay (`CallbackReplay`) needs the whole tape, refuses live tools, and fails with "unused recorded calls" if the guest stops early.
- `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/credentials.py::AuthorizedGet` and `::CredentialBroker` (AGT-25). One fixed HTTPS GET per tool name, host-held credential, response projection, verified TLS. The docs say "State-changing operations and idempotency need a separate design."
- `benchmarks/wlk/credential_broker.py`, `benchmarks/wlk/python_rpc.py`: live versus replay timing for the two paths above.
- DET-08 socket replay and DET-11 `CallbackReplay` (Rust, `wlk/crates/record`): exact tape replay with request hash checks. Same limitation: a tape is a finished, in-memory object.
- LNG-20: guest HTTPS through the CLI with `--net-allow`. The Python SDK keeps guest networking disabled; its only verified egress path is the RL-23 host tool exchange.
- Branch `feat/agt-16-idempotent-tools` (Codex, commit `de51caee`): research only, no code. It plans a SQLite reservation keyed by agent, turn and a length-framed call digest, blocks unknown outcomes, and cites Stripe idempotency keys. `feat/agt-17-side-effect-ledger` and `feat/agt-21-scale-to-zero-hibernation` have no commits past the base.
- `git grep -i "cassette\|idempotency-key"` finds only the specification and register text.

**Gap.** Nothing writes a call record to disk before the command finishes. A host crash loses the whole tape, so the restarted agent sends every request again. There is also no way to replay a prefix and then continue live, no idempotency key sent to the provider, and no state-changing HTTP operation.

## How others solve it

- **VCR.py** (cassette files, record modes `once` / `new_episodes` / `none`, request matchers on method, URI and body). It is built for tests: no fsync, no crash semantics, no handling of a request that was in flight at a crash.
- **mitmproxy server replay**: an intercepting proxy that replays recorded flows by request match. Same limits, and it needs a CA inside the client.
- **Temporal**: activity results are stored in the workflow's event history on the server. Activities are at-least-once. A worker crash after the provider acted but before completion was reported repeats the call. The docs recommend workflow ID plus activity ID as the provider idempotency key.
- **Restate**: `ctx.run` results go into the invocation journal on the Restate server. Same at-least-once window. The docs recommend a key from the deterministic `ctx.rand`.
- **DBOS Transact**: step outputs are written to `operation_outputs` (Postgres or SQLite) keyed by workflow ID and function ID, after the step finishes. Steps are at-least-once.
- **Stripe idempotency keys** and the IETF draft `Idempotency-Key` header: the provider stores the first response per key and returns it for repeats.
- **Write-ahead logs** (LevelDB log format, SQLite WAL): length plus checksum per record, truncate a torn tail on open, refuse corruption elsewhere.

## Design chosen

A pure-Python module `wasmer_rl/cassette.py` that plugs into the existing `exec_rpc(tools=...)` path. No Rust, engine or guest-policy change.

1. **`HttpCassette(path, scope)`**: an append-only journal file owned by one process at a time (`fcntl.flock`). Each record is a 4-byte length, a SHA-256 of the payload and the payload. On open it rebuilds an in-memory index and truncates only an incomplete or corrupt *last* record. Corruption anywhere else refuses to open. Writes are `os.write` then `os.fsync` (macOS `fsync`, the same level SQLite and Postgres use by default; `F_FULLFSYNC` is an option).
2. **Call key** `call_key(scope, turn, name, request)`: SHA-256 over length-framed fields. `turn` is the position of the call in this attempt. The same function is meant for AGT-16 (agent ID, turn, call hash).
3. **`HttpCassette.tools(operations)`** returns a fresh `{name: callable}` map for one attempt, with the turn counter at zero. For each guest call:
   - completed record with the same hash: return the recorded reply, no network;
   - completed record with a different hash: refuse (the agent diverged; like a Temporal non-determinism error);
   - intent record without a reply (crash while in flight): resend with the same `Idempotency-Key` if the operation declares the provider honours it, otherwise refuse with "outcome unknown" until the host records a resolution;
   - no record: write a durable intent first only when the provider has no idempotency key support, send, then append the reply durably and return it.
4. **`HttpOperation(url, method, ...)`**: one fixed host-chosen method and URL per tool name, like `AuthorizedGet`. The guest supplies only the body. HTTPS by default, plain HTTP only to a loopback address. Optional host credential, reflection check, no redirects, bounded size. The reply to the guest is the status code plus body. The request header `Idempotency-Key` carries the hex call key.

The deterministic key means the intent record is only needed for providers without key support. Calls to key-aware providers cost one fsync, the same as a DBOS step.

## Alternatives rejected

- **SQLite journal** (the AGT-16 plan): standard and safe, but two statements and a transaction per call cost more than one appended record, and the journal only needs append and lookup. Kept the key format compatible so AGT-16 can store it in SQLite.
- **Change the Rust recorder to stream to disk**: touches the DET-11 tape format and all replay users. Larger blast radius for the same result.
- **Transparent TLS-intercepting proxy for raw guest sockets**: needs guest networking enabled in the SDK and a guest-trusted CA. That is a security policy change and is deferred to a separate sub-feature (AGT-22b).

## Expected blast radius

One new Python module, its tests, docs and one benchmark script. Existing `exec_rpc`, credentials, replay tape and manifest behaviour are unchanged. Risks: journal files contain reply bodies (private data, same warning as RL-23 tapes); fsync cost on the hot path; a provider that ignores the key can still apply a resent in-flight request twice, so that path is opt-in per operation.

## How it will be measured

Same Mac, same loopback provider process for every system, which applies an effect once per `Idempotency-Key` when given one and counts every request. Workload: one agent making N sequential POST calls. Measured: per-call overhead of the durability layer (p50/p95/p99), throughput, recovery time after `SIGKILL` at a random call, and duplicate requests and duplicate effects under a crash storm. Competitors: Temporal (CLI 1.10.2 dev server, `temporalio` 1.38.0), Restate (server 1.8.1 from npm, `restate-sdk` 1.6.0), DBOS (`dbos` 3.8.0 on SQLite). Each is run in its documented default way and with its recommended idempotency key.
