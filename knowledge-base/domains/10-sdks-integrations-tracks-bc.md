# Domain 10 — SDKs, Framework Integrations, Track B/C & GPU Bridge (`SDK`, `INT`, `INF`, `APP`, `WEB`, `ACC`)

## 1. Read First
- `SPECIFICATION.md` (Sections 11–13 & 18–20)
- `vendor/wasmer-next/lib/sdk/` & `vendor/wasmer-engine/lib/c-api/`
- `vendor/wasmer-next/wlk/crates/vfs-web/`, `vnet-web/`, `stdio-web/`

## 2. Core Invariants
- **Zero-Friction Drop-In Adoption (`INT-01..07`):** Compatibility shims (`SandboxFusion POST /run_code`, Pydantic Monty `external_lookup`, `veRL`, `TRL`, `OpenEnv`, `Prime verifiers`, `Gymnasium VectorEnv`) must match upstream wire/Python signatures so users switch without rewriting training loops.
- **Shared Runtime Across Tracks A, B, and C:** Track B (`APP-01..07` `<50 ms` `InstaBoot` app previews + coupled App+DB undo) and Track C (`WEB-01..04` deterministic Web Time-Machine cassettes) must build directly on the same CoW checkpointing (`CHK`) and `OverlayFs`/`vnet` primitives rather than forking separate engines.
