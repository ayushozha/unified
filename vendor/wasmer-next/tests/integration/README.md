# Wasmer integration tests

End-to-end tests of the product. See [docs/workflows/testing.md](../../docs/workflows/testing.md)
for how they fit with the other suites.

| Directory | Tests | Run with |
| --- | --- | --- |
| `cli/` | the `wasmer` CLI, run as a subprocess | `make test-integration-cli-ci` |
| `ios/` | the iOS integration | `make test-integration-ios` |
| `real-packages/` | registry packages (Bash, PHPix, static-web-server, WordPress); see its [README](real-packages/README.md) | `make test-real-packages` |

## CLI snapshot tests

`cli/tests/snapshot.rs` runs WebAssembly files through `wasmer run` and stores
their output as [insta](https://github.com/mitsuhiko/insta) snapshots in
`cli/tests/snapshots/`.

To update snapshots, install `cargo-insta` and review the changes:

```sh
cargo install cargo-insta
cd cli
cargo insta test --review -- snapshot
```
