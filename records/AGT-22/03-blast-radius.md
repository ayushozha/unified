# AGT-22 · Durable HTTP calls with idempotency keys

A host-side journal records every HTTP call a guest makes through a host tool. After a crash the agent runs again, gets recorded replies without any network traffic, and resends an interrupted call with the same `Idempotency-Key`. For providers without keys it refuses to guess and asks the host to decide.

| Area | Status | Finding | Verification |
| --- | --- | --- | --- |
| Memory and MMU safety | MITIGATED | Pure Python on the host. Every record is length-checked against a fixed limit before it is read, requests and replies are capped at 65,536 bytes, and the journal keeps only completed replies in memory. | Tests feed oversized records, a damaged length and a torn tail. Agent end-of-run physical footprint and RSS medians: host path 22,757,952 and 34,799,616 bytes against 20,644,344 and 32,063,488 for the raw client; guest path 421,430,472 and 641,417,216 bytes, almost all of it the existing CPython sandbox, not the journal. |
| Determinism and branch isolation | MITIGATED | The key is SHA-256 over scope, turn, tool name and request bytes, so the same agent run gives the same keys. A run that asks for something different at a recorded position is refused, not silently re-sent. | Tests check key stability, the exact header sent, reopen returning recorded replies with no network request, divergence refusal both on the host and inside the guest, and SIGKILL before and after the provider applies the effect. |
| Security and escape surface | MITIGATED | The guest still has no network. It sends only a body; the host fixes method, URL, credential and TLS settings. HTTPS is required except to loopback, redirects are not followed and credentials are checked for reflection. The journal holds reply bodies in the clear, is created 0600 and is not tamper-evident. | Parametrised tests reject plain HTTP to non-loopback hosts, bad methods, header injection and oversize bodies, and check that a reflected credential is refused. One process owns a journal at a time (flock), tested. |
| Cross-platform parity | MITIGATED | Uses os.open with O_APPEND, fcntl.flock and fsync, all available on macOS and Linux. F_FULLFSYNC is used only on macOS when full_sync is set. | Run on macOS arm64 only. Linux x86_64 and arm64 were not tested. |
| Compiler tiers | SAFE | No compiler or runtime change. The guest path uses the existing exec_rpc host-tool channel. | The installed wasmer_rl wheel built from this base ran all guest tests unchanged. |
| API and ABI stability | MITIGATED | One new optional SDK module, wasmer_rl.cassette. No existing function, class or record format changed. | Existing rpc, credentials and tool-grant tests pass unchanged next to the new tests (84 passed). |
| Hot-path latency | MITIGATED | Each live call adds one fsynced append after the reply (two for providers without keys). Nothing changes for code that does not use the cassette. | Per-call interval p50/p95/p99 under load 10.9 rising to 36.7: raw 310,917/418,500/541,416 ns, host cassette 313,500/447,417/569,709 ns, guest cassette 338,666/511,792/824,625 ns. Machine was shared with other agents. |
| Clean revert | SAFE | New files plus a two-line README link; nothing else depends on them. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Tests

- `python -B -m pytest -p no:cacheprovider -q tests/test_cassette.py tests/test_rpc.py tests/test_credentials.py tests/test_tool_grants.py`: 84 tests passed (25 new cassette tests) with the installed wasmer_rl wheel; load 38.45.
- `ruff check (6 changed Python files)`: Passed.
- `ruff format --check --line-length 110 (6 changed Python files)`: Passed.
- `lockf -k ~/.local/share/unified-ci/timing.lock python3 benchmarks/wlk/http_cassette.py`: 64 calls x 6 rounds on 8 systems, 8 keyed and 4 unkeyed crashes per system, plus 8 standby takeovers each for ours and Temporal. Every workflow completed; AGT-22 had 0 duplicate effects in every crash.

## Limits

- Not built: a transparent TLS-intercepting proxy for raw guest sockets. The guest has no network by default, so calls go through host tools. That proxy is left for AGT-22b.
- Cold restart of the guest path took a median 1.74 s from kill to next request, slower than Restate (0.58 s) and DBOS (1.36 s). Almost all of it is the sandbox compiling CPython again, because each sandbox uses a fresh temporary compile cache (`commands.rs::CommandWorld::new`). A prepared standby avoids it (15.6 ms median).
- macOS arm64 only. Numbers were taken on a shared machine with load averages between 10 and 38.
