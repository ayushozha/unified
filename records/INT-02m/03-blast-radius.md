# INT-02m · Temporary list reductions

On the original main native extension, adding only the compiler change reduced repeat checkout medians to 314 µs for empty tuples and 619 µs for pairs. The original two sources completed 6.33× and 7.84× faster than Monty 1.7.0 and 6.74× and 6.86× faster than Monty 1.8 beta 4. The six first checkouts of each program also favored the candidate, with or without pool creation. This result covers temporary integer lists and tuples consumed immediately by the supported reductions.

The change is isolated to the optional compiled adapter. Both observed builds passed the 79 compiler tests and 600 independent value and name-binding checks. Tests used the actual list contents and a fresh world, including empty tuples, exact buffer limits and failed assertions.

| Area | Scope and verification |
|---|---|
| Memory and mmu safety | List storage is private to a fresh world. The 32-page limit includes the length and any shared empty tuple. A full row must fit before any column is stored. Large ranges can still pay the interpreter fallback cost. Read scalar, tuple and empty tuple bytes from snapshots. Check the exact one-page limit and the next rejected append. Check that a new world starts empty. |
| Determinism and branch isolation | Only the comprehension element can see its private induction local. Every reduction resets the count. Successful assignments publish only after the entire call. All 600 signed-range and binding checks passed on each of two builds. A false assertion after an increment preserved a single increment and kept the iterator out of the global scope. |
| Security and escape surface | No imports, dynamically supplied identifiers, callbacks or Python bytecode execution on the host. The original source length, syntax limits and fuel budget remain. Changing grants, shadowed builtins, rejected element calls, mixed effects, traps and fuel exhaustion are covered by the compiler tests. |
| Cross platform parity | The code emits portable Wasm operations on fixed-width integers. Platform results are limited to ARM64 macOS. Checked the same Python change on the unchanged macOS native extension and the optimized native build. Linux x86_64 and Linux arm64 remain untested. |
| Compiler tier compatibility | The existing Program path selects Cranelift with fuel. No backend, ABI or instruction accounting changes. All listed tests exercised the existing Program API. LLVM and Singlepass were not tested. |
| Api and abi stability | Only the optional integer compiler accepts new source forms. The default WASIX adapter and public checkout contract remain unchanged. The installed Python manifests differ only in _numeric.py. Both sides use a byte-identical native extension. |
| Hot path latency impact | The first use includes compilation. A failed guard or trap may add speculative work before the ordinary WASIX feed. Measurements include two unmodified tuple programs and six separate controls. The original programs each had six first uses and 30 subsequent checkouts. The six controls had four first uses and 48 subsequent checkouts each. |
| Clean revertability | The work changes no persisted state or public ABI. Existing signed integer, callback and record paths remain available. The binary diff from the base through a0b67e6c passed git apply --reverse --check. |

## Independent timings

Medians in microseconds from four processes. First use is per source in the same pool. Each warm value covers 48 checkouts. Baseline and candidate use the same experimental native extension.

| Program | Base first | Changed first | Base warm | Changed warm | Monty 1.7 warm | Monty 1.8 beta 4 warm |
|---|---:|---:|---:|---:|---:|---:|
| count_integers | 50,003.81 | 1,886.81 | 49,997.98 | 118.58 | 1,025.88 | 1,152.12 |
| count_triples | 53,457.44 | 1,615.85 | 53,229.19 | 232.54 | 1,910.90 | 2,042.60 |
| modulus_total | 48,806.62 | 1,689.65 | 47,678.19 | 148.65 | 630.25 | 591.06 |
| sum_affine | 51,262.42 | 2,369.04 | 51,122.48 | 587.92 | 1,753.27 | 1,724.88 |
| tuple_offsets | 635,128.54 | 2,508.85 | 47,999.62 | 64.02 | 456.65 | 416.58 |
| varying_bounds | 625,433.85 | 2,454.92 | 47,079.62 | 43.62 | 149.71 | 164.77 |

## Original tuple programs

Each program uses its original 100,000-element input. Times in microseconds are medians of six first checkouts or 30 later checkouts. The first checkout excludes pool creation. The column including setup starts before entering the pool. Memory is the median after all six checkouts with the idle pool still open, summed over the driver and all live child processes.

| Program | Runtime | First | Including setup | Later | Physical MiB | RSS MiB |
|---|---|---:|---:|---:|---:|---:|
| empty_tuples | Main | 1,207,838.02 | 1,207,849.02 | 1,184,106.17 | 704.18 | 969.70 |
| empty_tuples | Main with lists | 2,395.12 | 2,411.12 | 314.35 | 23.58 | 45.72 |
| empty_tuples | Optimized | 1,215,305.94 | 1,215,322.69 | 49,987.17 | 419.28 | 637.76 |
| empty_tuples | Optimized with lists | 2,375.40 | 2,391.48 | 325.94 | 23.59 | 45.69 |
| empty_tuples | Monty 1.7.0 | 4,614.40 | 5,167.96 | 1,990.88 | 29.73 | 46.47 |
| empty_tuples | Monty 1.8.0b.4 | 4,721.06 | 5,273.73 | 2,118.29 | 29.90 | 46.79 |
| pair_tuples | Main | 1,223,494.44 | 1,223,506.75 | 1,199,063.48 | 694.24 | 959.41 |
| pair_tuples | Main with lists | 2,968.25 | 2,980.50 | 619.02 | 24.57 | 46.75 |
| pair_tuples | Optimized | 1,230,557.73 | 1,230,572.08 | 64,946.69 | 428.87 | 638.95 |
| pair_tuples | Optimized with lists | 2,860.42 | 2,875.15 | 607.83 | 24.38 | 46.49 |
| pair_tuples | Monty 1.7.0 | 8,070.56 | 8,480.67 | 4,853.79 | 41.42 | 58.16 |
| pair_tuples | Monty 1.8.0b.4 | 7,520.92 | 8,001.00 | 4,244.06 | 41.52 | 58.42 |

During the tuple runs, macOS recorded 642 decompressions, zero compressions and no swaps. The compressor held 825 fewer pages and occupied 266 fewer pages by the end. The system used 16,384-byte pages. Shared pages can count more than once in summed RSS. An idle snapshot cannot identify a peak or assign system-wide compressor activity to a process.

Four first uses per independent control were inconclusive. The corresponding warm medians on the optimized build improved by 2.98–8.65× over Monty 1.7.0 and 2.93–9.72× over Monty 1.8.0b.4. These figures cover only the six isolated controls.

Reference measurements use the frozen local evidence directory. The experiment JSON includes the replay command, source hashes and memory sampling limitations.

The later test-only edit at `9178316f` replaced a dictionary constructor with a literal. The installed Python package stayed byte-identical to `b2f22ae1`, the original measurement pin. The revised test file passed all 11 cases against the frozen jointfinal build in 9.67 seconds. Ruff checks and the 110-column format check passed. These checks add no timing samples to the benchmark.

## Reversal

From the isolated branch, the following command stages the reverse diff.

```sh
git diff --binary 2cff8de2 HEAD | git apply --reverse --index
```

No PR was opened. A release or merge decision is outside this experiment.
