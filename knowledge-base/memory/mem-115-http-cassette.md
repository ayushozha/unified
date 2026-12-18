# AGT-22 · Durable HTTP calls that are never sent twice after a crash

`wasmer_rl.cassette.HttpCassette` writes each host-tool HTTP reply to an fsynced append-only journal before the guest sees it. A restarted agent gets recorded replies with no network traffic. An interrupted call is resent with the same `Idempotency-Key` (SHA-256 of scope, turn, tool name and request). Without provider keys it raises `OutcomeUnknown` and waits for `resolve()`.

[Measured results](../../records/AGT-22/02-experiment-and-benchmark.json), taken with load averages 10 to 38 on a shared machine:

- Per-call overhead is small: p50 339 µs inside the guest and 314 µs on the host, against 311 µs with no durability. DBOS was 1.07 ms, Temporal local activities 0.98 ms, Restate 10 ms, Temporal activities 48 ms.
- Every keyed crash in every system finished with 0 duplicate effects. With product defaults (no key wired), DBOS, Temporal and Restate each repeated the interrupted call in 4 of 4 crashes; Temporal local activities repeated 135 times. AGT-22 refused all 4 and repeated none.
- Cold restart is the weak spot. Kill to next request: host path 68 ms, guest path 1.74 s, Restate 0.58 s, DBOS 1.36 s, Temporal 2.76 s. The guest time is the sandbox compiling CPython again, since each sandbox gets a fresh compile cache.
- A booted standby blocked on the journal lock (`wait=True`) took over in 15.6 ms median; a Temporal standby worker took 2.61 s.

Traps: keep the journal outside rewindable guest storage and per tenant; it is not tamper-evident. Give each command in one agent a different `first_turn`.
