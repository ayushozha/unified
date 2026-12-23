# RL-20 · Blast radius

## What changed

- New crate `wasmer-env-registry` at `vendor/wasmer-next/lib/sdk/env-registry`: an environment manifest, packing into a `.webc`, and a content-addressed registry in a directory with publish, resolve, list, yank and verified load.
- One new line in the root `Cargo.toml` and one package entry in `Cargo.lock`. No third-party crate was added.

## Who is affected

Nobody yet. No existing crate depends on it and no existing code changed.

## Measured cost

Apple M3 Max, release build, 9 fresh processes per row. Other builders were compiling: the 1-minute load was 55.40 before and 68.78 after on 16 cores, so treat the p95 and p99 values as noise-heavy. Times are p50 / p95 / p99 in milliseconds and cover opening, resolving, verifying, compiling the environment and its verifier, and creating one world.

| Package | Source | Cold (9 samples) | Warm | Warm samples | Footprint / RSS after |
| --- | --- | --- | --- | ---: | --- |
| small | Loose WAT files (today) | 2.72 / 29.63 / 29.63 | 2.31 / 4.19 / 11.31 | 1800 | 7.0 / 18.6 MB |
| small | Loose Wasm files | 2.73 / 53.35 / 53.35 | 2.28 / 5.35 / 32.40 | 1800 | 6.9 / 18.5 MB |
| small | Registry | 2.71 / 4.17 / 4.17 | 2.28 / 3.42 / 5.64 | 1800 | 6.8 / 18.4 MB |
| 8 MiB | Loose WAT files (today) | 59.87 / 209.00 / 209.00 | 61.05 / 165.40 / 206.53 | 180 | 73.5 / 85.0 MB |
| 8 MiB | Loose Wasm files | 39.99 / 127.43 / 127.43 | 31.18 / 84.10 / 106.13 | 180 | 73.5 / 85.1 MB |
| 8 MiB | Registry | 34.57 / 87.09 / 87.09 | 43.17 / 96.55 / 120.95 | 180 | 73.4 / 85.0 MB |

- **Small package (2.5 KB): no measurable difference.** Compiling takes almost all the time. Resolving took 93 µs and the verified load 52 µs at p50. The registry rows that look faster are within the noise.
- **8 MiB of module data: slower than loose Wasm.** A warm load took 43.2 ms against 31.2 ms. The verified load alone took 10.5 ms, because the bytes are read, hashed as a package and hashed again per module. It beat the WAT files, which must be parsed (61.1 ms).
- **Resolving** reads the whole index file of one name: 19 µs with 1 version, 66 µs with 100 and 538 µs with 1,000 at p50.
- **Publishing** took 23.4 ms at p50, with full disk syncs.
- "Cold" is the first load in a process. The files had just been written, so reading from a cold disk was not measured.
- No hosted registry was compared, because this pass allows no network calls.

## Problem found by the benchmark

The first version grew the read buffer as it read. macOS kept the freed pieces, and 21 loads of the 8 MiB package ended at 265 MB, against 74 MB for loose files. The code now checks the file length and allocates once. The final numbers above are from the fixed version.

## Edge cases

EC-450 to EC-458 in `knowledge-base/blast-radius-and-edge-cases.md`: concurrent publishing, changed blobs, swapped index lines, yanks and pins, build metadata, unsafe names, file modes, old checkpoints and untrusted publishers.

## Not covered

No CLI or Python binding, HTTP client or server, signatures (SEC-21), or host cap on a package's page and fuel limits. Only import-free worlds with discrete integer spaces load. Linux and Windows were not built.

## Revert

`git revert -m 1 <merge_sha>`. Not executed.
