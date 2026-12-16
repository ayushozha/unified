# Working in this repo as an agent

Before your first edit, read `docs/CONTRIBUTING.md` and
`docs/workflows/build.md` in full, plus the documents below that cover whatever
you are about to touch. Skipping one of them does not exempt you from what it
says. `docs/README.md` indexes all developer documentation.

| Always read                     | For                                                    |
| ------------------------------- | ------------------------------------------------------ |
| `docs/CONTRIBUTING.md`          | PR expectations, commit format, lint gates, code style |
| `docs/architecture/overview.md` | the crate map, layering, dependency rules, submodules  |
| `docs/workflows/build.md`       | toolchain setup, compiler backends, fast iteration     |
| `docs/workflows/testing.md`     | test suites, fixtures, where engine (WAST) tests live  |
| `docs/SECURITY.md`              | supported versions, how to report vulnerabilities      |

Before changing a subsystem, read its document under `docs/architecture/`
(kernel, ABI and code generation, filesystems, networking, execution, the v1
adapter, SDK and CLI, browser, ...). Before changing the WASIX v2 ABI, read
`docs/workflows/abi-changes.md`.

Trust the repository more than any doc. `Makefile` targets and `--help`
output beat external docs, and docs.wasmer.io lags this repository.

## Before you write code

Every new test, fixture, syscall implementation, or backend arm has a
sibling in this repo that already does the same kind of thing. Find it and
match its location, naming, and structure. If you cannot find one, say so
before inventing a layout.

Before implementing a new mechanism, state the design in one or two
sentences and get agreement. Prioritise the smallest diff that slots into
existing machinery. Work already done is not an argument for keeping a
shape: if the design is wrong, say so rather than defending it.

## Debugging the runtime

`docs/workflows/debugging.md` has the details. The essentials:

- Logging: `RUST_LOG` with standard `EnvFilter` syntax, for example
  `RUST_LOG="warn,wlk_kernel=debug" wasmer run file.wasm`.
  `wlk_trace=trace` logs every completed syscall. `-v` to `-vvvv` set the
  default level to warn/info/debug/trace and raise the `wasmer*`,
  `wasix*` and `wlk*` targets one level higher.
- Run the workspace CLI: `cargo run -p wasmer-cli --features cranelift -- run file.wasm`.
- Inspect a module with `wasm-tools print file.wasm` (pipe it through `grep`
  or `head`), author test cases with `wasm-tools parse file.wat -o file.wasm`,
  reduce hard cases with `wasm-opt` and `creduce`.
- Engine WAST tests and `tests/ignores.txt` live in wasmerio/wasmer-engine; see
  `docs/workflows/engine-development.md`.

## Tests

- Fixes to the WASIX v1 adapter get tests in `lib/wasix/v1-adapter/tests/`;
  guest C/C++ fixtures go in `lib/wasix/v1-adapter/tests/wasm_tests/`. Run
  `make test-wasix1`.
- New WASIX v2 program tests go in `tests/wasix/suite/`, built from source
  with `wasixcc`. Never check in prebuilt wasm for them. Keep v1 adapter and
  product compatibility tests out of `tests/wasix/`. Setup, filters,
  expected failures and blessing are in `docs/workflows/wasix-suite.md`.
- Kernel changes are tested in the separate `wlk/` workspace
  (`cd wlk && cargo nextest run --workspace --locked`); root `cargo test`
  does not reach it.
- ABI changes land in one commit: canonical WIT and generator, kernel, import
  shim, libc C glue and wrappers, and tests. Regenerate and check the generated
  code as described in `docs/workflows/abi-changes.md`.

## Personal execution preferences

The gitignored `AGENTS.override.md` is the user's personal addendum. When
it exists, it overrides this file's defaults.
