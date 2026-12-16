# LNG-05 · SQLAlchemy transactions inside a private WASIX workspace

Add pinned SQLAlchemy 2.x and typing-extensions to the offline wheel loader and use the stock CPython 3.13.15 WebC with checked Bash and coreutils dependencies. The ORM example stores rows in a private guest SQLite file.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Only reviewed package bytes are loaded. The ORM closes sessions and disposes the engine after each request. | Tested guest startup and teardown across fresh and reused workspaces. Measurement reports retained host memory after each run. No peak or compression claim. Median final physical footprint and RSS were 432,637,080 and 673,759,232 bytes, then 435,094,680 and 676,282,368 bytes. |
| Determinism and branch isolation | Committed data persists across commands in one workspace. A fresh environment starts with no prior observations. | Verified second-process reads through raw SQLite, whole transaction rollback on a duplicate key and nested savepoint recovery. |
| Security and escape surface | The guest database path is fixed under the private workspace. Values are bound across the ORM interface. | Checked Unicode, quotes and SQL punctuation, and verified all archives by digest before first use. No host directory or external network was exposed. |
| Cross platform parity | This image uses a newer pinned WebC because the original fixture trapped in normal ORM use. | Tested guest Python 3.13.15 and SQLite 3.53.3 on macOS arm64 with host Python 3.12. The original fixture still serves the math workload. Linux was not tested. |
| Compiler tier compatibility | All runtime modules and Python packages are stock binaries and wheels. | Tested the default compiler. The underlying cause of the original guest trap remains unconfirmed. |
| Api and abi stability | An optional runtime reference in a bundle manifest selects a pinned guest with its dependencies. Existing bundles retain their defaults. | Ran the math image tests again. No Python extension or WASIX ABI change. |
| Hot path latency impact | One warm operation is one inserted row, read and commit. Compare raw SQLite with SQLAlchemy sessions. | Measured 128 warm operations per path inside WASIX. ORM sessions add a material cost. The benchmark excludes imports and schema setup. Warm p50 / p95 / p99 were 816,084 / 1,377,375 / 1,526,875 ns, then 1,546,375 / 2,309,292 / 2,745,709 ns. Throughput was 1,101.15 and 593.78 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 installed image tests passed against the local WASIX Python package.
- Ruff passed on the implementation, tests and benchmark.
- Formatting passed for the changed Python files.
- The three earlier offline math image tests passed with the updated loader.
- Downloaded and checked the stock runtime and both universal wheels.
- Both paths inserted, read and committed all 129 expected bound values in the same order.

The example uses synchronous single-writer SQLite. A host timeout may occur after a commit. Reconcile before retrying. The older guest failed with an indirect call type mismatch even though simple direct SQLite calls worked. No engine fix is claimed.
