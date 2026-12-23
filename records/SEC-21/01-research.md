# SEC-21 · Research: verifiable rollout receipts

## Problem

A worker reports a reward for an episode. A trainer, a buyer or an auditor who did not run the episode has to take that number on trust. The gap in the register is a signed receipt of (module, seed, actions, fuel, reward) that a third party can check, cheaply by signature or fully by running the episode again.

## What was searched

`git grep -i` for `ed25519`, `dalek`, `receipt`, `signature`, `deterministic_id` and `world_state_digest` over the whole repository, every `Cargo.lock`, `knowledge-base/index/`, and the unmerged `feat/inf-03-offline-license` branch (read only).

## What exists and is reused

- **A real environment to replay.** `vendor/wasmer-next/lib/sdk/world` (SDK-02, SDK-06): `World::reset_episode(seed)` and `World::step(action)` run an import-free, fuel-metered Wasm module. No host input can reach the guest, so seed and actions decide the result. `src/parity.rs` already replays recorded episodes, but it compares plain JSON and proves nothing about who produced it or which module ran.
- **State digest.** `wasmer_engine::compute_slot_memory_group_digest` and `compute_world_state_digest` (`lib/engine/src/entities/world_checkpoint.rs`) hash logical memory and globals with BLAKE3. The `.wchk` checkpoint format uses them.
- **Module digest.** `Module::info().hash` is the SHA-256 of the compiled Wasm bytes.
- **Fuel.** `AgentBudget` (`world/src/budget.rs`, AGT-19) already measures what each call used on top of ENG-17 metering.
- **Engine configuration.** `Engine::deterministic_id()` names the compiler, optimisation level, fuel metering, NaN handling and interrupts. It does not name the CPU.
- **Record and replay.** `wlk-record` (DET-05, DET-08, DET-11) and the ledger (AGT-17) hash tapes with SHA-256 "to detect corruption, not forgery". They record host calls, which these worlds do not have. `benchmarks/wlk/socket_replay.py` and `tau_replay.py` replay other kinds of guest. RL-25a checks that the grader interpreter is intact, not who reported a score.
- **Signatures.** Nothing on `main` signs anything. INF-03 (unmerged) verifies Ed25519 licences with `ring`. `ring` 0.17.14 is in the `wasmer-next` and `wasmer-engine` lockfiles; `ed25519-dalek` is in none.

## Options compared

| Question | Choice | Why |
| --- | --- | --- |
| Signature crate | `ring` 0.17.14 | Already locked in both vendored trees and used by INF-03. It is new to the separate `wlk/Cargo.lock` only. `ed25519-dalek` would add a second Ed25519 implementation. |
| Envelope | [DSSE](https://github.com/secure-systems-lab/dsse/blob/master/protocol.md) with an [in-toto Statement v1](https://github.com/in-toto/attestation/blob/main/spec/v1/statement.md) payload | The signature covers the payload type and the exact bytes, so there is domain separation and no canonicalisation during verification. Sigstore and SLSA use the same format. COSE_Sign1 needs a deterministic CBOR encoder and a COSE crate that no lockfile has. |
| Step commitment | SHA-256 hash chain | One hash of two blocks per step, one signature per episode. A Merkle tree would prove one step without the others, which nobody has asked for. |
| Where the code goes | `wlk-rollout-receipt` for format and signatures, `wasmer-world` feature `receipts` for recording and re-execution | A party that checks only signatures needs no Wasm engine, and WLK crates may not depend on Wasmer (`wlk/scripts/check-engine-free.py`). |

Ed25519 follows [RFC 8032](https://www.rfc-editor.org/rfc/rfc8032). `ring` accepts public keys of small order, under which one signature can fit many messages. As libsodium does, the verifier refuses those keys.

## Design

- **Signed core:** module SHA-256, verifier SHA-256 (the code that computed the reward; here the module itself), engine configuration, page and per-call fuel limits, seed, step count, chain head, total fuel, total reward, end flags and final state digest. 64-bit integers are decimal strings and the reward is its IEEE-754 bits, so no JSON reader can round them.
- **Chain:** the start hashes a domain string, the environment, the seed and the first observation. Each link hashes the previous link, the step index, the length-prefixed action and observation, the reward bits and the end flags.
- **Canonical form:** a decoder re-encodes what it read and refuses any byte that differs.
- **No timestamp.** Two runs of one rollout give the same bytes. A caller who needs a time stores it beside the envelope.
- **Three checks:** signature only (`verify`); signature and chain against a transcript (`verify_transcript`); re-execution from seed and actions (`Program::verify_receipt`).
- **Keys** come from the caller as a 32-byte seed. Nothing here generates or stores one.

## What a receipt does not prove

- With only the signature, it proves who said it, not that it is true. Re-execution proves the content.
- It does not stop a worker from running many seeds or action lists and reporting the best. The trainer must assign the seed. An episode that stopped early is visible because neither end flag is set.
- Steps that trapped or ran out of fuel are never committed, so they are not in the receipt.

## Blast-radius hypothesis

Additive: one new crate, one new file and an off-by-default feature in `wasmer-world`, with two lines in its `lib.rs`. No engine file changes. The risks are a canonical-form hole, which adversarial tests cover, and per-step cost, which Gate 3 measures. `World` compiles without NaN canonicalisation, so a module that exposes NaN payload bits could give a different digest on another CPU type. That would refuse an honest receipt, never accept a false one.
