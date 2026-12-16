# Changing the WASIX v2 ABI

The WASIX v2 guest ABI is defined once, in annotated WIT under
`lib/wasix/codegen/wit`, and generated into the kernel, the engine glue and the
guest libc. This page is the procedure for changing it. For the design (what
the ABI is, what is generated where, and why) see
[Guest ABI and code generation](../architecture/abi-and-codegen.md).

## The one-commit rule

An ABI change lands in this repository as one commit containing all of:

- the WIT change (`lib/wasix/codegen/wit/*.wit`) and any generator change
  (`lib/wasix/codegen/src`), with updated generator goldens;
- the regenerated Rust bindings: `wlk/crates/abi/src/generated.rs`,
  `wlk/crates/syscalls/src/generated.rs`, `lib/wasix/exec/src/generated.rs`;
- the regenerated guest C glue under `guest/libc` and any hand-written libc
  wrappers that use the change;
- the kernel implementation, and the import-shim or execution-layer work if the
  call needs it;
- tests.

Splitting it leaves the drift checks red in between. Other users of
wasix-org/libc2 need a libc revision with the same ABI.

## Before you edit

Read `lib/wasix/codegen/wit/README.md`. It defines the naming rules and every
annotation (`@nr`, `@c`, `@size`, `@align`, `@slice`, `@returns`, `@noreturn`,
`@unsupported`, ...). Unknown annotations are an error, and every record must
carry `@size` and `@align`, which the generator checks against the layout it
computes.

Keep to the ABI's rules (see
[the ABI's shape](../architecture/abi-and-codegen.md#shape-of-the-abi)):

- Never change an existing import's signature. Add a new syscall or extension
  instead, as Linux does (`clone3`, `openat2`).
- Linux syscalls go in `syscalls.wit` with riscv32's number and semantics.
  wasm-specific primitives go in `ext.wit`; their names must not collide with
  syscall names.
- Struct layouts are riscv32's, which are byte-identical to wasm32's.

## Steps

1. **Edit the WIT** in `lib/wasix/codegen/wit/`.

2. **Regenerate and bless everything** from the repository root:

   ```bash
   # Kernel and exec Rust bindings (wlk/crates/{abi,syscalls}, lib/wasix/exec)
   WASIXV2_CODEGEN_BLESS=1 cargo test -p wasix-exec --test generated

   # Guest libc C glue (guest/libc) and the generator's golden files
   WASIXV2_LIBC_BLESS=1 cargo test -p wasix-codegen --test guest_libc --locked
   WASIXV2_CODEGEN_BLESS=1 cargo test -p wasix-codegen --test generated
   ```

   The first command writes the three generated Rust files. The second writes
   the five C files: `arch/wasm32/bits/syscall.h.in`,
   `arch/wasm32/wasixv2_syscalls.h`, `arch/wasm32/wasixv2_ext.h`,
   `src/internal/wasm32/wasixv2_dyn.c` and
   `src/internal/wasm32/wasixv2_asserts.c`. If the exec crate no longer builds
   against the stale bindings, regenerate them with the CLI below first. The third rewrites
   `lib/wasix/codegen/tests/golden/`, which includes a snapshot of the real
   ABI's C glue (`golden/wasixv2_c`), so any WIT change also changes the goldens
   and shows up in review as a C diff.

   The generator CLI writes the same outputs individually, run from the
   repository root so the header records the WIT path relative to it:

   ```bash
   cargo run -p wasix-codegen -- abi --wit lib/wasix/codegen/wit --out wlk/crates/abi/src/generated.rs
   cargo run -p wasix-codegen -- syscalls --wit lib/wasix/codegen/wit --out wlk/crates/syscalls/src/generated.rs
   cargo run -p wasix-codegen -- exec --wit lib/wasix/codegen/wit --out lib/wasix/exec/src/generated.rs
   cargo run -p wasix-codegen -- c --wit lib/wasix/codegen/wit --libc guest/libc
   ```

3. **Implement it in the kernel.** A new syscall appears as a `Syscalls` method
   whose generated default returns `ENOSYS`; override it on `Kernel`
   (`wlk/crates/kernel/src/lib.rs` and the subsystem module). The `Syscall`
   request enum, its dispatch and the `Layered` forwarding are generated, so
   layers such as `Trace` and `SyscallEntry` need no change. The native runner
   (`wlk/crates/native`) translates only the calls it lists; add a translation
   there if native programs should reach the new call. An extension that needs
   engine work (stacks, tables, instances) is implemented in `lib/wasix/exec`.

4. **Update the libc side.** Add or adjust the hand-written wrappers in
   `guest/libc` that call the import. Extension prototypes and the types defined
   in `ext.wit` come from the generated `arch/wasm32/wasixv2_ext.h`. If an extension in `ext.wit` used by
   `lib/wasix/codegen/compat-libc` changed, update `compat-libc/src/wasixv2_ext.h`
   and the wrappers; `cargo test -p wasix-codegen --test generated compat_libc`
   checks them against the WIT.

5. **Check the WASIX v1 adapter** if the change touches a call it uses:
   `lib/wasix/v1-adapter` serves v1 imports through the same `Syscalls` trait.

6. **Add tests:**
   - kernel unit tests in `wlk/crates/kernel/src/tests/` (run them from `wlk/`,
     which has its own lockfile: `cargo test -p wlk-kernel --locked`);
   - a guest program in `tests/wasix/suite/`, built from source with
     `wasixcc` (see [the guest suite](wasix-suite.md)). Never check in
     prebuilt wasm for it.

7. **Rebuild the sysroots** to try the change from C:

   ```bash
   make -C guest/libc wasixv2-sysroot wasixv2-sysroot-asyncify
   ```

   See [Build](build.md) for the toolchain this needs.

## Verify

Run the drift checks without the bless variables; when one is stale it names the
bless variable that regenerates it:

```bash
cargo test -p wasix-exec --test generated
cargo test -p wasix-codegen --locked
```

The second runs the generator's goldens, the `compat-libc` checks and the
`guest_libc` check. Then build both workspaces and run the affected tests:

```bash
cargo check --locked -p wasix-runtime -p wasix-exec -p wasix-v1-adapter
(cd wlk && cargo check --workspace --locked && cargo nextest run --workspace --locked)
```

CI runs the Rust drift check in `.github/workflows/test.yaml`, the C drift check
in `.github/workflows/guest-libc.yml` (triggered by changes under `guest/` and
`lib/wasix/codegen/`), the generator tests in the product test stage, and the
WLK workspace in `.github/workflows/wlk.yml`.
