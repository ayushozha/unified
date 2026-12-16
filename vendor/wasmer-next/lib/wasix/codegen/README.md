# wasix-codegen

The wasixv2 guest ABI, the Linux syscall ABI for wasm32 guests, and the generator for its
bindings. [Guest ABI and code generation](../../../docs/architecture/abi-and-codegen.md)
describes the design, and [Changing the ABI](../../../docs/workflows/abi-changes.md) the
procedure.

- `wit/`: the ABI, written as annotated WIT. [`wit/README.md`](wit/README.md) describes the
  conventions and every annotation.
- `src/`: `wasix-codegen`, which reads the WIT and generates the host-side Rust (the ABI types,
  the `Syscalls` trait and the wasm import shims) and the musl C glue.
- `tests/`: golden tests for the generator, including a snapshot of the C glue for the real ABI,
  so that an ABI change shows up in review as a C diff.
- [`compat-libc/`](compat-libc/README.md): the public `<wasix/...>` context and function
  headers and standalone wasm32-wasixv2 wrappers, compiled into programs alongside their libc.

Generated Rust is committed in `lib/wasix/exec` and `wlk/crates/{abi,syscalls}`, and
generated C in `guest/libc`.

## Changing the ABI

An ABI change lands as one commit with all regenerated outputs, the kernel and
libc changes, and tests. The procedure, the bless variables and the drift
checks are in [Changing the ABI](../../../docs/workflows/abi-changes.md). Run
the generator's own tests with `cargo test -p wasix-codegen`.
