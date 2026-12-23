# SEC-21 · Blast radius

## What changed

- New crate `wlk-rollout-receipt`: the receipt, its hash chain, the signed envelope and the signature check. It needs no Wasm engine.
- New module `wasmer_world::receipt` behind the off-by-default feature `receipts`: record a rollout, check a transcript, or run the episode again.
- `ring` is new to `wlk/Cargo.lock`. It was already in the `wasmer-next` lockfile.

Nobody is affected until they enable the feature.

## Measured cost

5 processes of 3,000 episodes (198,808 steps) each. Machine contended: nine other builders were compiling. 1-minute load before and after each round: 155.17, 136.08, 115.25, 100.77, 88.69, 76.23. The timing lock serialises benchmarks only, not that load.

| Run | Steps per second | Change | Step p50 / p95 / p99 (µs) |
| --- | ---: | ---: | --- |
| `World` alone | 93,464 |  | 8.8 / 14.8 / 36.0 |
| With the fuel meter | 93,281 | -0.2% | 8.8 / 14.4 / 30.8 |
| Receipt built | 91,073 | -2.6% | 9.4 / 18.9 / 35.4 |
| Receipt built and signed | 82,173 | -12.1% | 9.9 / 25.2 / 59.2 |

Throughput was noisy. Across the five processes the change against plain World ranged from +1.8% to -14.8% for a built receipt and from -6.2% to -18.7% for a signed one, and in two processes the signed arm was faster than the unsigned one. The parts timed on their own (about 97 ns per link and 19 µs per signature at the median) add up to about 26 µs per 66-step episode, so part of the -12.1% may be machine load. Repeat on an idle machine before quoting it.

| Once per episode | p50 / p95 / p99 (µs) |
| --- | --- |
| Sign | 19.4 / 22.5 / 37.4 |
| Check the signature | 45.8 / 52.0 / 94.0 |
| Check the signature and transcript | 52.4 / 63.2 / 100.0 |
| Run the episode again | 580.9 / 1249.4 / 1833.8 |

One chain link takes 97.2 ns at the median, timed in groups of 1,000. A receipt is 1,113 bytes. Episodes here average 66 steps, so the fixed cost per episode weighs more than it would in long ones.

## Dimensions

| Area | Status | Finding | Verification |
| --- | --- | --- | --- |
| Memory and mmu safety | SAFE | No unsafe code in the library. Recording keeps one hash and a few counters, whatever the episode length. Envelopes over 16 KiB are refused before parsing. | The benchmark example has one unsafe call that reads Darwin memory counters. Memory per arm was not isolated. |
| Determinism and branch isolation | MITIGATED | The same rollout gives identical bytes in two compilations, on another thread and in separate processes. A failed step changes neither world nor record. NaN payload bits could differ between CPU types (EC-493). | two_runs_give_identical_bytes, a_failed_step_leaves_no_trace, and same_envelope_in_every_process in the benchmark. Not run on another CPU type. |
| Security and escape surface | MITIGATED | A signature alone does not show that a reward is true (EC-490). Small-order keys, other spellings and other payload types are refused. Private keys come from the caller; ring does not wipe them from memory. | Every single-bit flip of the lowest bit of each byte and every truncation of an envelope is refused; eight signed lies are each caught by re-running; four RFC 8032 vectors pass through the signing path. No outside cryptography review. |
| Cross platform parity | MITIGATED | Pure Rust apart from ring, which supports Linux, Windows and macOS on x86-64 and arm64. | Built and tested on macOS arm64 only. |
| Compiler tier compatibility | SAFE | No compiler change. The engine name in the receipt separates compiler settings, so a different one is refused rather than misjudged. | Tested with Cranelift, the only compiler World uses. |
| Api and abi stability | SAFE | New crate, new module and an off-by-default feature. World gains no change without the feature. The wlk lockfile gains ring and its dependencies; the wasmer-next lockfile gains only the new crate. | All existing wasmer-world tests pass; clippy is clean with and without the feature. |
| Hot path latency impact | SAFE | Plain World steps are untouched. A signed rollout ran at 82,173 steps per second against 93,464 plain (-12.1%). | Step p50 / p95 / p99: plain 8.8 / 14.8 / 36.0 us, signed 9.9 / 25.2 / 59.2 us, at 1-minute load 76.23 to 155.17. |
| Clean revertability | SAFE | New files, one feature and two lines in wasmer-world lib.rs. | The branch diff applied in reverse in a spare Git index gives the base tree. |

## Edge cases found

EC-490 (a signature is not proof of a reward), EC-491 (small-order keys), EC-492 (other spellings of one receipt), EC-493 (NaN bits on another CPU) and EC-494 (receipts after an engine upgrade).

## Not run

- Linux and Windows builds.
- Verification on another CPU type.
- WASIX and Python guests, which receipts do not cover.
- wasmer-rl and wasmer-cli test suites; both use wasmer-world without the new feature.

## Revert

`git revert -m 1 <merge_sha>`.
