# SEC-17c · `unified-scope`, the scope sidecar

`vendor/wasmer-next/lib/scope-sidecar` builds `unified-scope`: one session per process, JSON Lines on stdio (`PROTOCOL.md`). `start` verifies the policy digest and builds a host-network sandbox with `ScopePolicy` as its rules and the work folder at `/work`; `run` streams base64 output and denials as they happen; `exit` carries the run's denial count; `bye` is the last event and the process then exits. Unix only; Windows spawns it through WSL2. Guest e2e tests are `#[ignore]` (they download packages): run `cargo test -p unified-scope -- --include-ignored`.

[Measured results](../../records/SEC-17c/02-experiment-and-benchmark.json).
