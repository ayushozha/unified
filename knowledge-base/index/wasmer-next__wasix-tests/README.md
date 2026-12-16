# Crate Index: `wasix-tests` (`vendor/wasmer-next/tests/wasix`)

- **Source tree:** `wasmer-next` · **Files:** `9` · **Lines:** `5162` · **Functions:** `189` (`44` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/browser.rs` | 479 | 19 (1) | `panics` | Browser export uses the native fixture parser and compiler, never native xfail baselines. |
| `src/build.rs` | 249 | 8 (3) | `panics` | Building a fixture configuration into a wasixv2 module with wasixcc. |
| `src/fixture.rs` | 475 | 15 (3) | `panics` | Discovering fixtures under `suite/` and parsing their directives into runnable configurations. |
| `src/main.rs` | 467 | 18 (5) | `locks`, `panics` | Runs the wasixv2 test suite: builds every fixture under `suite/`, and the upstream suites |
| `src/run.rs` | 425 | 15 (5) | `locks`, `panics` | Running a built module with `wasmer run` and checking the result against the fixture's |
| `src/upstream/libc_test.rs` | 353 | 8 (3) | `asyncify`, `panics` | musl's libc-test (`upstream/libc-test`): functional, regression and math tests, each a program |
| `src/upstream/ltp.rs` | 1692 | 59 (2) | `mmap-cow`, `asyncify`, `panics` | The Linux Test Project (`upstream/ltp`, wasix-org's fork with the wasixv2 patches): the tests |
| `src/upstream/mod.rs` | 716 | 35 (20) | `asyncify`, `locks`, `panics` | Upstream test suites built from the submodules under `upstream/`: musl's libc-test, the Open |
| `src/upstream/posix.rs` | 306 | 12 (2) | `asyncify`, `panics` | The Open POSIX Test Suite (`testcases/open_posix_testsuite` in `upstream/ltp`): one program per |
