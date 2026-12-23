# SEC-21 · Rollout receipts

A valid signature proves who reported a reward. Only `Program::verify_receipt`, which runs the episode again from the seed and actions you assigned, proves the reward.

- Format: `vendor/wasmer-next/wlk/crates/rollout-receipt` (in-toto Statement in a DSSE envelope, Ed25519 through `ring`, no Wasm engine). Recording and re-running: `vendor/wasmer-next/lib/sdk/world/src/receipt.rs`, feature `receipts`.
- Use: `program.rollout(seed)`, `rollout.step(action)`, `rollout.finish().sign(&key)`. Keys come from the caller.
- The same rollout and key always give the same bytes. Never add a timestamp to the signed part. A test pins the format digest: change the format only under a new version name.
- `ring` accepts small-order public keys, so the verifier refuses them (EC-491).
- The receipt names the `wasmer-world` version. Keep that version to re-run old receipts (EC-494).

[Measured results](../../records/SEC-21/02-experiment-and-benchmark.json).
