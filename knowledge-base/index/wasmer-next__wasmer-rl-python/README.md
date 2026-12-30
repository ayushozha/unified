# Crate Index: `wasmer-rl-python` (`vendor/wasmer-next/lib/sdk/rl-python`)

- **Source tree:** `wasmer-next` · **Files:** `7` · **Lines:** `1630` · **Functions:** `91` (`6` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/commands/effects.rs` | 173 | 12 (2) | — | Opt-in ledger for host tools whose effects cannot be rewound (AGT-17). |
| `src/commands/rpc.rs` | 321 | 9 (1) | — | One offline Python process, with a bounded request / reply pipe. |
| `src/commands.rs` | 403 | 17 (1) | — | — |
| `src/frames.rs` | 84 | 2 (2) | — | Checked descriptions of observation frames inside a snapshot. |
| `src/lib.rs` | 434 | 39 (0) | `unsafe` | Python bindings for Wasmer World. Guest execution runs without the GIL. |
| `src/multi_agent.rs` | 153 | 9 (0) | — | The native half of `wasmer_rl.multi_agent`. Observations and actions cross as JSON. |
| `src/reactor.rs` | 62 | 3 (0) | — | Byte-only boundary for an explicitly selected compact language guest. |
