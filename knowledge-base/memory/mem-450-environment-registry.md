# RL-20 · Environment registry

`vendor/wasmer-next/lib/sdk/env-registry` packs an environment and its verifier into one `.webc` and publishes it to a plain directory: a Cargo-style index (one JSON line per version) and OCI-style blobs named by SHA-256. It is outside `wlk/` because crates there may not depend on the engine.

- Hold the file lock from reading the index until it is renamed. Without it, concurrent publishers lose versions.
- Hash and decode the same private copy of a package, never a mapped file.
- Allocate the read buffer once. Growing it left 265 MB in the process after 21 loads of 8 MiB; one buffer stayed at 74 MB.
- Only `=x.y.z` pins a yanked version. `=1.1` does not.
- Packing turns WAT into Wasm, so checkpoints made from the loose file do not restore.
- Digests do not prove who published. That needs a signature over `Entry::digest` (SEC-21).

[Measured results](../../records/RL-20/02-experiment-and-benchmark.json).
