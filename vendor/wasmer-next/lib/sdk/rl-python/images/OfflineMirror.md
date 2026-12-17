# Transfer an offline image

The sender needs a verified local fixture checkout and prepared wheel cache. The receiving host needs the same trusted source revision and a compatible [Python SDK](../README.md) for execution. Packing, verification and installation use Python's standard library. No network access is required for these three stages.

From this directory, set `WASMER_TEST_FILES` and `WASMER_RL_WHEELS` following the [image setup](README.md). Prepare the selected bundles on the connected host first. Include `shell` only after building the pinned command tools, Git and dash. Choose a fresh path with an existing parent directory.

```sh
python3 -S -B mirror.py pack /path/to/worker.tar chronolab testing math
python3 -S -B mirror.py verify /path/to/worker.tar chronolab testing math
```

Transfer the tar through your normal offline media process. On the receiving host pass the same bundle names. Order does not matter. Choose a new directory in private storage.

```sh
python3 -S -B mirror.py install /path/to/worker.tar chronolab testing math --target "$HOME/worker-data"
export WASMER_RL_WHEELS="$HOME/worker-data/wheels"
export WASMER_TEST_FILES="$HOME/worker-data/fixtures"
python3 -I -B -m pytest -p no:cacheprovider -q test_math_image.py test_chronolab_image.py
```

The standard tar contains only the pinned assets, including dependencies. The installer constructs the expected header for each file from its local source revision. It streams bytes through a size and digest check, validates padding and the complete end marker and publishes the private directory only after success. Repacking with other tar software can change the headers and cause rejection. Preserve the original archive. A partial transfer, an unrecognized entry or a changed file requires a fresh export. Existing output paths are never intentionally overwritten. Use a local filesystem supporting hard links for publication and a private destination parent.

## Full transfer check

Tested selections were `analytics bridge chronolab clients database math python313 shell testing validation web`. Two exports with reversed selections produced identical bytes and a platform tar reader confirmed the inventory. The [measured archive](../../../../../../records/INF-04/02-experiment-and-benchmark.json) carries 70 files with 223,713,266 payload bytes and 223,774,720 archive bytes. SHA-256 is `f9b3146ba47f6e7b09e416673aa744a561cf8d741aa707b8b1b3e91c1022edf4`. The one-time export took 229.07 ms.

Reproduce installation timings with `python3 -B benchmarks/wlk/image_mirror.py` from the repository root. Each fresh process installs three times. The independent check rereads all installed files after each timed operation. The directory baseline reads and verifies each file with the existing in-memory loader. The archive streams to private storage.

| Input | Cold p50 ms | Warm p50 ms | p95 ms | p99 ms | Footprint / RSS MiB | System swap-outs |
|---|---:|---:|---:|---:|---:|---:|
| Directories | 154.13 | 151.76 | 161.26 | 161.26 | 191.96 / 202.38 | 0 / 0 |
| Archive | 147.08 | 143.54 | 166.15 | 166.15 | 20.13 / 30.68 | 0 / 0 |

Two processes ran per input on an Apple M3 Max, giving only four warm samples each. Upper percentiles are the maximum. File caching and system memory pressure can affect both methods. Memory is sampled after the last write. No fsync, transport, remote service or guest execution is timed. The separate guest tests run a symbolic calculation, a pandas aggregate and a command on the restored images.
