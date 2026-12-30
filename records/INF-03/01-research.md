# INF-03 • Offline license verification

The existing `benchmarks/omniworld/deploy/static_worker.py::build` and `package` produce a self-contained worker with offline fixtures and a file digest list. This protects a trusted transfer against corruption. It says nothing about who issued a license, which deployment it authorizes or when it expires. In `benchmarks/omniworld/engine/src/main.rs:3571-3578`, main starts `incident::serve` immediately. In `src/incident.rs:174-211`, that opens the request stream, selects scratch and constructs both worlds. Authorization belongs before those operations.

## References and alternatives

Both vendor/wasmer-next/Cargo.lock:5215 and vendor/wasmer-engine/Cargo.lock:3265 already resolve ring 0.17.14. Follow its [Ed25519 example](https://docs.rs/ring/0.17.14/ring/signature/index.html) and `src/signature.rs:398` (UnparsedPublicKey::verify) with `src/ec/curve25519/ed25519/verification.rs:34-37` (ED25519). Use the [OpenSSL pkeyutl interface](https://docs.openssl.org/3.6/man1/openssl-pkeyutl/) to independently sign test licenses. A shared HMAC would give each deployed verifier the signing authority. An online check would break isolated deployments. A public key read from the same location as the license would let the submitter replace both.

## Scope and checks

Enable verification only in explicit customer builds. Pin the issuer's public key and deployment name during the build. Check a bounded signed record with a product and version, deployment name and UTC validity interval. Reject malformed or missing inputs and wrong scope before any worker starts. No private issuer material belongs in a binary, fixture tree or benchmark record. Leave the existing build unchanged. Check boundaries, signature changes, key and deployment mismatches, malformed input and launch refusal. Compare verified results, startup cost, warm latency, memory and throughput against the regular worker. The deployment trusts the build pipeline, host clock and local operator. A disconnected copy cannot detect revocation or count hosts. The authorization applies to admission of a new worker. No per-turn clock or network dependency.
