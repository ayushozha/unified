# WASIX v2 ABI review: baseline (2026-12-13)

Shared starting context for the two independent reviewers. Facts only; "suspected" notes are leads, not designs.
All paths are relative to the wasmer-next checkout (`/var/lib/semantic.home-semantic/work/wasmer-next-abi-review`, origin/main `9bfdc04`). Line numbers are as of that commit.

## 0. Summary of the baseline findings

* **334 imports, one import module `wasixv2`**: 315 Linux syscalls (`syscalls.wit`, riscv32 names/numbers) + 19 "extensions" (`ext.wit`). There is **no** separate `wasixv2-dylink` import module: dylink is a *second `Abi` implementation* (`wasix-dylink`, `lib/wasix/dylink`) that wraps a base ABI (wasixv2 or wasix1) and supplies the behaviour behind the 4 `dl_*` imports and the 3 `closure_*` imports, plus the standard wasm-ld dynamic-link imports (`env.*`, `GOT.mem`, `GOT.func`). Beyond the imports, the ABI also includes **guest exports the host calls** (`_start`, `wasixv2_thread_start`, `wasixv2_vfork_return`, table/TLS/stack-pointer exports, asyncify exports, `__wasm_*` helpers) and a **host-read guest struct** (libc's `start_block`, offset 20), see section 5. Only the first is in the WIT.
* No earlier "Linux validation / custom import review" document exists in the repo or its history (section 1). The Linux-side pass was redone at baseline depth (section 1.2).
* Highest-signal smells in the 19 custom imports (details in section 4):
  1. **Dead / contradicted parameters**: `dl_open`/`dl_sym` `caller-addr` is documented as selecting the module's runtime path / RTLD_NEXT base, but the host rejects any non-zero value (`EOPNOTSUPP`) and libc always passes 0. `dl_sym` with `RTLD_DEFAULT` (documented as supported in ext.wit) returns `EINVAL`.
  2. **Hidden ABI outside the WIT**: `thread_spawn`'s `start-arg` is "defined by the guest" per ext.wit, yet the host's dylink loader reads a `tls_base` field at **offset 20** of libc2's `struct start_block`; the guest exports `wasixv2_thread_start`/`wasixv2_vfork_return` are only prose; `ext.wit` imports are hand-declared in libc (`wasixv2_ext.h`, compat-libc) with no drift check against the WIT (the docs say so explicitly for the former).
  3. **Inconsistent result/error conventions**: `startup_size` returns raw `u32` (no error channel; `E2BIG` would arrive as a huge unsigned value); positive non-error results (`dl_next_init` 0/1, `stack_save` 0/1, `checkpoint` 0/1); `ENOSYS` vs `EOPNOTSUPP` vs `ESTALE` used for "this module/engine cannot do that" depending on layer; `stack_restore` has no error channel (traps), `reflect_signature` partially writes outputs on error.
  4. **Capabilities depend on hidden module properties** (asyncify instrumentation, dynamic linking, exporting `__indirect_function_table`/`__wasix_exec_table`, sys engine vs browser) and are not discoverable except by calling and seeing ENOSYS/EOPNOTSUPP: e.g. `closure_*` are `EOPNOTSUPP` in any non-dynamically-linked wasixv2 module; `stack_save/restore` are `ENOSYS` unless asyncify-instrumented; `context_*` only on the sys engine; `checkpoint` is always `ENOSYS` (declared, unimplemented, no kernel override).
  5. **Extensibility gaps**: `thread_spawn` takes 32-bit `ulong` flags (cannot carry `clone3`-only 64-bit flags such as `CLONE_CLEAR_SIGHAND`, `CLONE_INTO_CGROUP`), has no size/reserved field, and overlaps `clone`/`clone3` (which refuse `CLONE_VM` unless vfork). `call_dynamic`, `dl_*`, `closure_prepare`, `context_*` have no flags/reserved args except `call_dynamic`'s single flag, `dl_open`'s RTLD flags. `reflect_signature` u16 counts, `stack-snapshot` fixed 24-byte layout.
  6. **wasm64**: explicitly unsupported (kernel address spaces are 32-bit); pointer-sized aliases exist (5 `@pointer-sized` types) but several extension fields are hard-coded 32-bit (`dl-handle` is `u32` yet documented as C `void *`, the `start_block` offset 20, `stack-snapshot` fields, startup block "ulong"-sized words, `uc_mcontext` slots).
  7. **No feature negotiation / ABI version**: only link-time import resolution (a module fails to link if it imports something the host lacks); WIT package is `wasixv2:linux@0.1.0` but the version is not exposed to guests/hosts at run time.

## 1. Prior validation results

### 1.1 Search outcome

* Searched `docs/architecture/{abi-and-codegen,execution,compatibility,wasix1-adapter,kernel}.md`, `docs/workflows/abi-changes.md`, `lib/wasix/codegen/wit/README.md`, `lib/wasix/dylink/README.md`; `git log --all` greps for "validate", "audit", "abi", "custom import"; all remote branches (`origin/backport/pr-6956`, `build-metadata-publish`, …).
* **No prior ABI validation / custom-import review document exists in-tree** (`docs/plans/` did not exist before this review). The only history hit is `c2eddfd` (2026-12-05, "docs: consolidate plans into architecture and workflow docs") which deleted `docs/RISCV.md`, `docs/PREEMPTION.md`, `docs/ARCHITECTURE.md` etc. into the current `docs/architecture/*`. Those old blobs could not be fetched (the blob-filtered clone has no credentials: `fatal: could not fetch … from promisor remote`), so their content was not inspected. The previously reported "mostly clean vs Linux" validation therefore lives outside this repo; it is not reproducible from the checkout.
* What the docs *do* record, which is the closest thing to a self-assessment:
  * `docs/architecture/abi-and-codegen.md` "Shape of the ABI" and "Wasm-specific extensions": the design rules (typed imports, name+signature stable, no optional imports / no version suffixes, `ENOSYS` for unsupported, multiplexed syscalls untyped, return = `long` value or `-errno`).
  * `docs/architecture/compatibility.md`: the table of known deviations from Linux (section 1.2 uses it).
  * `docs/workflows/abi-changes.md`: "Never change an existing import's signature. Add a new syscall or extension instead" and the "one-commit rule".
  * `lib/wasix/codegen/wit/README.md`: layouts "cross-checked against clang record-layout dumps of the Linux UAPI headers and musl's riscv32 headers", enforced by `@size/@align` asserts and by generated `wasixv2_asserts.c` (musl layout asserts). **That check covers `syscalls`/`types` records only; `ext.wit` imports have no libc-side check** (docs: "no check compares [wasixv2_ext.h] with the WIT").

### 1.2 Linux-side baseline (redone at baseline depth)

Method: read the WIT headers/annotations, the generator README, the kernel `Syscalls` impl entry points for the syscalls with wasm-specific semantics, `docs/architecture/compatibility.md`, and the libc glue for the Linux-mirroring imports with obvious wasm deviations. This is *not* a per-syscall semantic audit of the 315 entries.

**Mirrors Linux (riscv32 generic table):** 315 syscalls with riscv32 numbers (`@nr`), asm-generic errno/signal/flag values, time64 only (`*_time64`), 64-bit `off_t` (`pread64`, `preadv`, `ftruncate64`, `fallocate`, `fadvise64_64` take `i64`), `statx`, `renameat2`, `faccessat2`, `clone3`, `openat2`, `close_range`, `futex_waitv` etc.; flags kept as raw bits (kernel validates, unknown `open` flags ignored as Linux); struct layouts riscv32 == wasm32 (`@size/@align` checked, musl asserts generated); return = `long`/`-errno`; kernel defaults to `ENOSYS` for anything not overridden.

**Deliberate deviations found (all documented in WIT docs or compatibility.md):**

| # | Deviation | Where | Note |
|---|-----------|-------|------|
| L1 | `lseek` is 64-bit in/out (`(i32,i64,i32)->i64`) under riscv32's `lseek` number; riscv32 has only `llseek`. `mmap` takes a *byte* offset `i64` (riscv32 `mmap2` counts 4096-byte units) under `mmap`'s number. | syscalls.wit `lseek`, `mmap` (`@c-one-slot`) | Intentional "riscv32 is the reference, not a copy". Returned `lseek` offset is an `i64`, so the `-errno` convention for it is "negative i64"; `mmap` returns `slong`/`uptr`: libc treats `(unsigned)r > -4096` as error, so the top 4 KiB of the 4 GiB address space can never be returned by `mmap`/`brk`. |
| L2 | `clone`/`clone3` only do two forms: vfork (`CLONE_VM\|CLONE_VFORK`, returns once, host later calls the guest export `wasixv2_vfork_return`) and fork (no `CLONE_VM`, asyncify build only, else `ENOSYS`); `newsp` must be 0 (`EINVAL`); everything else with `CLONE_VM` must go through the custom `thread_spawn`. | syscalls.wit `clone`; execution.md "Fork"/"Vfork" | Linux-visible `clone(CLONE_VM)` from a raw `syscall()` caller fails; musl `clone()` is re-implemented in `guest/libc/src/thread/wasm32/clone.c`. |
| L3 | `rt_sigreturn` is `@noreturn @unsupported` (traps): the return of libc's signal trampoline *is* the sigreturn. Signal delivery goes through the custom `signal_callback_register`. | syscalls.wit:747 | Linux ABI "signal frame" is replaced by a WASIX-defined `ucontext_t` slot protocol (816-byte ucontext, 128-byte siginfo, slots 0-5 host, 6-15 reserved, 16-31 guest). |
| L4 | `sigaltstack` moves only the shadow stack. | syscalls.wit:756 | wasm call stack not switched. |
| L5 | Page size 64 KiB (`AT_PAGESZ`, `getpagesize`), `PROT_EXEC` → `EACCES`, `mprotect` not enforced on guest accesses, `MAP_FIXED` limits, no `ptrace` register access, `execve` of ELF is `ENOEXEC`, `PR_SET_SYSCALL_USER_DISPATCH` `EINVAL`. | compatibility.md | Table of "where wasm limits compatibility". |
| L6 | Async signals only delivered on return from the next syscall (sys engine); `memory.atomic.wait` is not interrupted by signals/`FUTEX_WAKE` (only a kill). | compatibility.md | libc2 uses `SYS_futex` so it is unaffected. |
| L7 | 22 syscalls have **no kernel override**: 21 always return `ENOSYS`, and `rt_sigreturn` traps: `memfd_secret, pkey_mprotect/alloc/free, mbind, get_mempolicy, set_mempolicy, set_mempolicy_home_node, migrate_pages, move_pages, map_shadow_stack, userfaultfd, bpf, perf_event_open, swapon, swapoff, kexec_load, kexec_file_load, init_module, finit_module, delete_module`. 7 are tagged `@unsupported`; the rest are untagged, so the WIT cannot tell "ENOSYS forever" from "ENOSYS today". | `grep` of `wlk/crates/kernel/src` | Within Linux semantics (compiled-out syscalls give `ENOSYS`). |
| L8 | `AT_HWCAP` is 0; ELF entries (`AT_PHDR`, `AT_ENTRY`, …) absent. abi-and-codegen.md says WASIX defines "auxv hardware capability bits for wasm features" but `wlk/crates/kernel/src/startup.rs:18` emits `(AT_HWCAP, 0)` — doc/implementation gap. | startup.rs | |
| L9 | Four riscv32 table entries are omitted entirely (`lookup_dcookie`, `nfsservctl`, `riscv_hwprobe`, `riscv_flush_icache`). | wit/README.md | |
| L10 | `uname` reports `Linux 7.2.0-wasixv2`, `wasm32`. | abi-and-codegen.md | |

No contradictions between WIT docs and kernel were looked for beyond the above; the kernel-side Linux fidelity (error precedence, restart handling) is out of scope for this baseline.

## 2. Where the ABI is defined and implemented

| Layer | Location | Notes |
|-------|----------|-------|
| Source of truth (WIT, hand-edited, only `wit-parser` used) | `lib/wasix/codegen/wit/types.wit` (10598 lines), `syscalls.wit` (2022), `ext.wit` (283), `README.md` (annotation reference) | Package `wasixv2:linux@0.1.0`; both function interfaces use `@module(wasixv2)`. Annotations in doc comments: `@nr @c @size @align @slice @returns @noreturn @unsupported @import @c-one-slot @merged-i64 …`. |
| Generator | `lib/wasix/codegen/src` (`generate_abi`, `generate_syscalls`, `generate_exec`, `generate_c`), CLI `src/main.rs`; goldens `lib/wasix/codegen/tests/golden/` | Collision check between syscall and extension names. |
| Generated Rust | `wlk/crates/abi/src/generated.rs` (types/consts), `wlk/crates/syscalls/src/generated.rs` (`Syscalls` trait: every method defaults to `ENOSYS`; `Syscall` request enum; `Layered`), `lib/wasix/exec/src/generated.rs` (wasm import shims; `IMPORT_MODULE = "wasixv2"` at :40; `imports()` match at :42-… ; 334 `Function::new_typed_async`) | Drift check: `cargo test -p wasix-exec --test generated`. |
| Generated guest C | `guest/libc/arch/wasm32/bits/syscall.h.in`, `wasixv2_syscalls.h`, `src/internal/wasm32/wasixv2_dyn.c`, `wasixv2_asserts.c` | Drift check: `cargo test -p wasix-codegen --test guest_libc --locked`. **Syscalls only; the 19 extensions are not generated for libc.** |
| Hand-written C declarations of the extensions | `guest/libc/arch/wasm32/wasixv2_ext.h` (startup, thread_spawn, signal_callback_register, stack_save/restore, dl_*) and `lib/wasix/codegen/compat-libc/src/wasixv2_ext.h` (call_dynamic, reflect_signature, closure_*, context_*) | `guest/libc` header: no drift check ("no test checks against the WIT"); compat-libc: `cargo test -p wasix-codegen --test generated compat_libc` checks it against `ext.wit`. `checkpoint` has **no C declaration anywhere** (the docs mention a C interface `wasix_proc_checkpoint()`, which is not present in `compat-libc`). |
| Kernel (syscalls and the extension "syscall" methods) | `wlk/crates/kernel/src/lib.rs` (`impl Syscalls for Kernel`), subsystem files; `wlk/crates/syscalls/src/{function,dynamic}.rs` define the `FunctionOperations` and `DynamicLinker` capability traits the kernel delegates to | Kernel is engine-free: for `call_dynamic`/`closure_*`/`context_*`/`reflect_signature` it calls `caller.functions()`; for `dl_*` `caller.dynamic_linker()`; both `ENOSYS` if the execution layer supplied none. |
| Execution layer ("exec ABI instance") | `lib/wasix/exec/src/abi.rs` (`trait Abi`/`AbiInstance`/`PreparedImage`/`Role`), **`lib/wasix/exec/src/wasixv2.rs`** (`Wasixv2`, `Wasixv2Instance`: entry `_start` / `wasixv2_thread_start`, `wasixv2_vfork_return`, signal exports, table metadata), `process.rs`, `thread.rs`, `signal.rs`, `fork.rs` (asyncify `clone`/`clone3`/`stack_save`/`stack_restore` replacements), `function.rs`, `contexts.rs`, `dynamic.rs`, `asyncify.rs`, `loader.rs` | `Wasixv2::matches` = "imports anything from module `wasixv2`". `Abi::low_guard()` = true for wasixv2. |
| Dylink "ABI instance" | `lib/wasix/dylink/src/runtime/mod.rs` (`Native`, `CachedNative`, `Image<S>` = composed `Abi`; `StoreImage<S>` = `AbiInstance`; `compose()` in `policy.rs:~245`), `load.rs` (`open`), `closures.rs`, `graph.rs`, `startup.rs`, `forward.rs`, `policy.rs` (`LoadPolicy`, `NativePolicy`), `lib/wasix/dylink/README.md` | Selected only for modules with a `dylink.0` section; wraps the base ABI. Implements `dl_*`, `closure_*`, function-cacheability, `claim_image`/loader gate, plus all wasm-ld dynamic-link imports. Non-dynamic wasixv2 instances: `dl_*` → `ENOSYS`, `closure_*` → `EOPNOTSUPP` (`exec/src/abi.rs:~189,~236-330`). |
| WASIX v1 adapter | `lib/wasix/v1-adapter` (`calls/thread.rs:68 thread_spawn_v2`, `calls/function.rs`, `calls/stack.rs`, `calls/dynamic.rs`) | Serves v1 imports over the same `Syscalls` trait; uses `GuestFunctionOperations` with v1 buffer policy (`CallBufferPolicy`, `idempotent_closure_free`). Shows where the v1/v2 semantics of the "custom" imports diverge (below). |
| Guest libc2 | `guest/libc` (musl fork): `crt/wasm32/crt1.c` (`startup_*`), `src/thread/wasm32/clone.c` (`thread_spawn`, `wasixv2_thread_start`), `src/process/wasm32/vfork.c` (`wasixv2_vfork_return`), `src/signal/wasm32/sigtramp.c`, `src/setjmp/wasm32/*` (`stack_save/restore`), `src/ldso/wasm32/{dlopen,__dlsym,dlclose}.c` | wasixcc sysroots: eh (default), ehpic, asyncify. |
| Docs | `docs/architecture/{abi-and-codegen,execution,compatibility,kernel}.md`, `docs/workflows/abi-changes.md` | |

### 2.1 Non-import ABI elements the host depends on (not in the WIT unless noted)

| Element | Direction | Where used | Status in WIT |
|---------|-----------|------------|---------------|
| `_start()` | host→guest | `Wasixv2Instance::start` | none (implicit) |
| `wasixv2_thread_start(tid: i32, start_arg: u32)` | host→guest | `thread.rs:196`, `wasixv2.rs:140` | prose in `thread-spawn` doc |
| `wasixv2_vfork_return(child: i32)` (host passes the child's **pid**; ext/WIT doc say "child-tid") | host→guest | `process.rs:1444-1464` | prose in `clone` doc only |
| signal trampoline `fn(signo, siginfo*, ucontext*)` as a **table index** registered via `signal_callback_register`; ucontext slot protocol | host→guest | `exec/src/signal.rs` | prose in `signal-callback-register` doc (very detailed) |
| `__stack_pointer`, `__tls_base` (mutable global exports), `__indirect_function_table` / `__wasix_exec_table` (+ optional `__wasix_exec_table_stable` i32 global) | host reads/writes | `signal.rs:SignalExports`, `function.rs:TableMetadata` | none (`__wasix_exec_table_stable`: "no toolchain produces it" per execution.md) |
| `asyncify_start_unwind/stop_unwind/start_rewind/stop_rewind` exports | host→guest | `asyncify.rs:62-65` | none; asyncify detected by presence |
| `struct start_block` (libc2) with `tls_base` at **offset 20**, `stack` at offset 0 | host reads guest memory | `dylink/src/runtime/policy.rs:212-217` (offset 20); guest asm `wasixv2_thread_start` reads offset 0 | ext.wit says `start-arg` is "what the guest defines"; **host reads offset 20 in dylink case** |
| `__wasm_init_tls`, `__tls_size`, `__tls_align`, `__wasm_call_ctors`, `__wasm_apply_data_relocs`, `__wasm_apply_tls_relocs`, `dylink.0` section, `GOT.mem`/`GOT.func` imports, `env.__memory_base`, `env.__table_base`, `env.memory`, `env.__indirect_function_table` | wasm-ld dynamic linking ABI | `dylink/src/runtime/graph.rs`, `startup.rs` | ext.wit comment: "Side modules must export `__wasm_init_tls`, `__tls_size`, `__tls_align`" |
| Table indices 0,1,2 reserved (NULL, `SIG_IGN`, `SIG_HOLD`); link with `--table-base=3` | guest/host | ext.wit, abi-and-codegen.md | prose |

## 3. Import inventory

Totals: **334** imports in module `wasixv2` = 19 extensions (3.1) + 315 syscalls (3.2). Wasm types: `uptr/ulong/usize/slong/cstr/buf/*-ptr/fd` = `i32`; `u64/s64/loff` = `i64`. "gen:N" = line of the wasm shim in `lib/wasix/exec/src/generated.rs`.
Additional *non-generated* import definitions: `fork::imports` (`lib/wasix/exec/src/fork.rs:49-90`) **replaces** `clone`, `clone3`, `stack_save`, `stack_restore` for asyncify-instrumented wasixv2 modules; dylink adds the standard `env.*`/`GOT.*` imports of a dynamic main (and defines `env.memory/table/stack` for its own closure-stub modules, `closures.rs:185-312`).

### 3.1 Extension imports (custom, from `ext.wit`)

Result column: `slong` = `0 / value / -errno`. All wasm results are `i32`.

| # | Import | WIT signature | Wasm sig | Linux counterpart | Host impl (kernel → exec → engine side) | Known/suspected issues (see §4) |
|---|--------|---------------|----------|-------------------|------------------------------------------|----------------------------------|
| E1 | `startup_size` | `() -> u32` | `() -> i32` | custom (≈ kernel's initial stack build in `execve`; auxv) | `wlk/crates/kernel/src/lib.rs:1148`, layout `wlk/crates/kernel/src/startup.rs`; shim `generated.rs:426` | Only import returning `u32` instead of `slong`; error (`E2BIG`) is not representable; two-call size/get protocol is racy by construction; AT_HWCAP=0. |
| E2 | `startup_get` | `(buf: buf, len: usize) -> s32` (`@slice(buf,len)`) | `(i32,i32)->i32` | custom | `lib.rs:1162` (requires 16-byte aligned `buf`, `EINVAL` otherwise — **not documented in ext.wit**; also re-draws `AT_RANDOM` and overwrites `process.auxv` each call); shim `generated.rs:443` | Return type `s32` vs `slong`; hidden alignment error; side effects on repeat calls; no flags/version for block layout. |
| E3 | `thread_spawn` | `(flags: ulong, start-arg: uptr, parent-tid: s32-ptr, tls: uptr, child-tid: s32-ptr) -> slong` | `(i32 ×5)->i32` | ≈ `clone` with `CLONE_VM` (+`CLONE_THREAD`) minus `newsp` | `lib.rs:2256` → `wlk/crates/kernel/src/thread.rs:280 sys_thread_spawn` (non-thread path → `process.rs kernel_clone`); engine start `exec/src/thread.rs` (`THREAD_ENTRY` :196), `wasixv2.rs:134-146`; shim `generated.rs:469` | Overlaps `clone`/`clone3`; 32-bit flags; `parent-tid` doubles as pidfd slot; hidden `start_block` layout; no reserved/size field. |
| E4 | `signal_callback_register` | `(callback: u32) -> slong` | `(i32)->i32` | custom (replaces `rt_sigreturn`/signal frame) | `lib.rs:2771` → `wlk/crates/kernel/src/signal.rs:3064` (stores `trampoline = Some(callback)`, thread-group wide, **no validation, always 0**); delivery `exec/src/signal.rs`; shim `generated.rs:502` | Table index unvalidated at registration; frame layout is prose; wasm32-specific `uc_mcontext` slots; ucontext layout versioning only by "reserved slots". |
| E5 | `call_dynamic` | `(function: u32, values: const-buf, values-len: usize, results: buf, results-len: usize, flags: call-dynamic-flags) -> slong` | `(i32 ×6)->i32` | custom (libffi/dynamic call) | `lib.rs:1005` → `exec/src/function.rs:179`; shim `generated.rs:522` | Lax mode silently reshapes args/results; v1 vs v2 buffer policies differ; v128 `EOPNOTSUPP` on JS engine; requires table export. |
| E6 | `reflect_signature` | `(function: u32, argument-types: buf, argument-types-len: usize, result-types: buf, result-types-len: usize, result: reflection-result-ptr) -> slong` | `(i32 ×6)->i32` | custom | `lib.rs:1021` → `function.rs:247`; shim `generated.rs:558` | `result` is written even on `EINVAL`/`EOVERFLOW` (zeros/partial); u16 counts; `cacheable` "table never written" never produced by toolchain. |
| E7 | `closure_allocate` | `(closure: u32-ptr) -> slong` | `(i32)->i32` | custom (libffi closures) | `lib.rs:1041` → `function.rs:302` → `AbiInstance::closure_allocate` (default `EOPNOTSUPP` `exec/src/abi.rs:~189`; real impl only `dylink/src/runtime/mod.rs:1880`); shim `generated.rs:594` | Works only in dynamically linked images; guest-visible failure code differs by layer (`ENOSYS`/`EOPNOTSUPP`). |
| E8 | `closure_prepare` | `(backing: u32, closure: u32, argument-types: const-buf, argument-types-len: usize, result-types: const-buf, result-types-len: usize, env: uptr) -> slong` | `(i32 ×7)->i32` | custom | `lib.rs:1052` → `function.rs:315` → dylink `mod.rs:1892`, `closures.rs`; shim `generated.rs:619` | Same; global all-thread table write (loader transaction) per closure; `env: uptr` pointer-width. |
| E9 | `closure_free` | `(closure: u32) -> slong` | `(i32)->i32` | custom | `lib.rs:1074` → `function.rs:340` (v1 maps `EINVAL`→0 via `idempotent_closure_free`, v2 does not) → dylink `mod.rs:1918`; shim `generated.rs:657` | Double free `EINVAL` in v2 vs idempotent in v1. |
| E10 | `checkpoint` | `() -> slong` | `() -> i32` | custom (no Linux analogue; CRIU-ish) | **No implementation**: default `ENOSYS` (`wlk/crates/syscalls/src/generated.rs:279`); shim `generated.rs:677` | Dead import; ext.wit documents full semantics (return 0/1, `-EINVAL` for uninstrumented path) for something that can never be implemented as specified without asyncify; no libc/compat declaration. |
| E11 | `stack_save` | `(snapshot: stack-snapshot-ptr, val: s32-ptr) -> slong` | `(i32,i32)->i32` | custom (setjmp for asyncify) | asyncify only: `exec/src/fork.rs:205` (swapped in by `fork::imports`, `wasixv2.rs:~64`); otherwise default `ENOSYS`; shim `generated.rs:694` | Returns 0/1 (not errno); bad memory → engine trap not `-EFAULT`; hidden "must be instrumented". |
| E12 | `stack_restore` | `(snapshot: const-stack-snapshot-ptr, val: s32)` `@noreturn` | `(i32,i32)->()` | custom (longjmp) | asyncify only: `fork.rs:235`; stale/unsaved snapshot ⇒ `RuntimeError` trap (`asyncify.rs:1522-1546`); default `ENOSYS` ⇒ trap; shim `generated.rs:721` | No error channel; "must not be called after its frame returned" is a guest UB that traps the process. |
| E13 | `context_create` | `(entry: u32, id: u64-ptr) -> slong` | `(i32,i32)->i32` | custom (v1 `context_create`; greenlet) | `lib.rs:963` → `function.rs:128` → `contexts.rs`; shim `generated.rs:749` | `EOPNOTSUPP` unless sys engine; `u64` id. |
| E14 | `context_switch` | `(id: u64) -> slong` | `(i64)->i32` | custom | `lib.rs:975` (wraps task state `Running`) → `function.rs:155`; shim `generated.rs:776` | Interaction with signals, fork, threads, cancellation (see §4.13). |
| E15 | `context_destroy` | `(id: u64) -> slong` | `(i64)->i32` | custom | `lib.rs:994` → `function.rs:165`; shim `generated.rs:797` | |
| E16 | `dl_open` | `(file: cstr, flags: dl-flags, search-path: cstr, caller-addr: uptr, handle: dl-handle-ptr, err: buf, err-len: usize) -> slong` | `(i32 ×7)->i32` | custom (≈ userspace `ld.so`; no Linux syscall) | `lib.rs:1085` → `exec/src/dynamic.rs:30` → dylink `mod.rs:2091`, `load.rs:224 open`; shim `generated.rs:819` | `caller-addr` dead/rejected; `file` max 4096, `search-path` max 65536 (undocumented); RTLD_LOCAL-only rejected; `$ORIGIN` unsupported; `ESTALE`/`ENOEXEC`/`EOPNOTSUPP`/`ENOSYS` as load failure kinds. |
| E17 | `dl_sym` | `(handle: dl-handle, symbol: cstr, caller-addr: uptr, addr: uptr-ptr, err: buf, err-len: usize) -> slong` | `(i32 ×6)->i32` | custom | `lib.rs:1109` → `dynamic.rs:75` → dylink `mod.rs:2165`; shim `generated.rs:856` | `RTLD_DEFAULT` → `EINVAL`, `RTLD_NEXT` / non-zero `caller-addr` → `EOPNOTSUPP`; symbol max 4096; error is `ENOENT` + message. |
| E18 | `dl_close` | `(handle: dl-handle) -> slong` | `(i32)->i32` | custom | `lib.rs:1126` → `dynamic.rs:92` → dylink `mod.rs:2264` | Refcount-only; never unloads; handle numbering = library index + 1 (handle `1` = main); no `err` buffer (libc fabricates message). |
| E19 | `dl_next_init` | `(ctors: uptr-ptr) -> slong` | `(i32)->i32` | custom | `lib.rs:1137` → `dynamic.rs:104` → dylink `mod.rs:2301`; shim `generated.rs:909` | Positive return (0/1) mixed with errno; cooperative protocol with libc lock; pop-then-write has requeue-on-fault path. |

### 3.2 Syscall imports (Linux-mirroring, from `syscalls.wit`)

Columns: import name; riscv32 `@nr`; WIT signature; wasm signature; annotations (`returns(T)` = Rust-side result type; `slice` = pointer+length merged on the Rust side); kernel `Syscalls` impl entry (`wlk/crates/kernel/src/lib.rs:N`; each delegates into subsystem `sys_*` functions; `?` = **no kernel override ⇒ always `ENOSYS` (rt_sigreturn: trap)**); wasm shim line.

| Import | nr | WIT signature | Wasm | Annot. | Kernel impl | Shim |
|---|---|---|---|---|---|---|
| openat | 56 | `(dfd: fd, filename: cstr, %flags: open-flags, mode: mode) -> slong` | `(i32 i32 i32 i32) -> i32` | returns(fd) | lib.rs:1197 | 927 |
| openat2 | 437 | `(dfd: fd, filename: cstr, how: const-open-how-ptr, usize: usize) -> slong` | `(i32 i32 i32 i32) -> i32` | returns(fd) | lib.rs:1210 | 958 |
| close | 57 | `(fd: fd) -> slong` | `(i32) -> i32` |  | lib.rs:1223 | 989 |
| close_range | 436 | `(fd: u32, max-fd: u32, %flags: close-range-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1227 | 1006 |
| dup | 23 | `(fildes: fd) -> slong` | `(i32) -> i32` | returns(fd) | lib.rs:1239 | 1035 |
| dup3 | 24 | `(oldfd: fd, newfd: fd, %flags: open-flags) -> slong` | `(i32 i32 i32) -> i32` | returns(fd) | lib.rs:1243 | 1052 |
| fcntl64 | 25 | `(fd: fd, cmd: fcntl-cmd, arg: ulong) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1255 | 1081 |
| flock | 32 | `(fd: fd, cmd: flock-op) -> slong` | `(i32 i32) -> i32` |  | lib.rs:1267 | 1103 |
| ioctl | 29 | `(fd: fd, cmd: ioctl-request, arg: ulong) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2217 | 1120 |
| read | 63 | `(fd: fd, buf: buf, count: usize) -> slong` | `(i32 i32 i32) -> i32` | slice(buf, count),returns(u32) | lib.rs:2229 | 1149 |
| write | 64 | `(fd: fd, buf: const-buf, count: usize) -> slong` | `(i32 i32 i32) -> i32` | slice(buf, count),returns(u32) | lib.rs:2242 | 1177 |
| readv | 65 | `(fd: fd, vec: const-iovec-array, vlen: ulong) -> slong` | `(i32 i32 i32) -> i32` | returns(u32) | lib.rs:1278 | 1205 |
| writev | 66 | `(fd: fd, vec: const-iovec-array, vlen: ulong) -> slong` | `(i32 i32 i32) -> i32` | returns(u32) | lib.rs:1290 | 1234 |
| pread64 | 67 | `(fd: fd, buf: buf, count: usize, pos: loff) -> slong` | `(i32 i32 i32 i64) -> i32` | slice(buf, count),returns(u32) | lib.rs:1302 | 1263 |
| pwrite64 | 68 | `(fd: fd, buf: const-buf, count: usize, pos: loff) -> slong` | `(i32 i32 i32 i64) -> i32` | slice(buf, count),returns(u32) | lib.rs:1314 | 1293 |
| preadv | 69 | `(fd: fd, vec: const-iovec-array, vlen: ulong, pos: s64) -> slong` | `(i32 i32 i32 i64) -> i32` | returns(u32) | lib.rs:1326 | 1323 |
| pwritev | 70 | `(fd: fd, vec: const-iovec-array, vlen: ulong, pos: s64) -> slong` | `(i32 i32 i32 i64) -> i32` | returns(u32) | lib.rs:1344 | 1354 |
| preadv2 | 286 | `(fd: fd, vec: const-iovec-array, vlen: ulong, pos: s64, %flags: rwf-flags) -> slong` | `(i32 i32 i32 i64 i32) -> i32` | returns(u32) | lib.rs:1361 | 1385 |
| pwritev2 | 287 | `(fd: fd, vec: const-iovec-array, vlen: ulong, pos: s64, %flags: rwf-flags) -> slong` | `(i32 i32 i32 i64 i32) -> i32` | returns(u32) | lib.rs:1375 | 1418 |
| lseek | 62 | `(fd: fd, offset: loff, whence: seek-whence) -> loff` | `(i32 i64 i32) -> i64` |  | lib.rs:1389 | 1451 |
| sendfile64 | 71 | `(out-fd: fd, in-fd: fd, offset: loff-ptr, count: usize) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1401 | 1473 |
| splice | 76 | `(fd-in: fd, off-in: loff-ptr, fd-out: fd, off-out: loff-ptr, len: usize, %flags: splice-flags) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1415 | 1504 |
| tee | 77 | `(fdin: fd, fdout: fd, len: usize, %flags: splice-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1431 | 1539 |
| vmsplice | 75 | `(fd: fd, uiov: const-iovec-array, nr-segs: ulong, %flags: splice-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1444 | 1570 |
| copy_file_range | 285 | `(fd-in: fd, off-in: loff-ptr, fd-out: fd, off-out: loff-ptr, len: usize, %flags: u32) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1457 | 1601 |
| truncate64 | 45 | `(path: cstr, length: loff) -> slong` | `(i32 i64) -> i32` |  | lib.rs:1473 | 1636 |
| ftruncate64 | 46 | `(fd: fd, length: loff) -> slong` | `(i32 i64) -> i32` |  | lib.rs:1484 | 1657 |
| fallocate | 47 | `(fd: fd, mode: falloc-flags, offset: loff, len: loff) -> slong` | `(i32 i32 i64 i64) -> i32` |  | lib.rs:1495 | 1678 |
| fadvise64_64 | 223 | `(fd: fd, offset: loff, len: loff, advice: fadvise-advice) -> slong` | `(i32 i64 i64 i32) -> i32` |  | lib.rs:1508 | 1709 |
| readahead | 213 | `(fd: fd, offset: loff, count: usize) -> slong` | `(i32 i64 i32) -> i32` |  | lib.rs:1521 | 1740 |
| sync | 81 | `() -> slong` | `() -> i32` |  | lib.rs:1531 | 1762 |
| fsync | 82 | `(fd: fd) -> slong` | `(i32) -> i32` |  | lib.rs:1535 | 1779 |
| fdatasync | 83 | `(fd: fd) -> slong` | `(i32) -> i32` |  | lib.rs:1541 | 1796 |
| syncfs | 267 | `(fd: fd) -> slong` | `(i32) -> i32` |  | lib.rs:1547 | 1813 |
| sync_file_range | 84 | `(fd: fd, offset: loff, nbytes: loff, %flags: sync-file-range-flags) -> slong` | `(i32 i64 i64 i32) -> i32` |  | lib.rs:1551 | 1830 |
| getdents64 | 61 | `(fd: fd, dirent: linux-dirent64-ptr, count: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1565 | 1861 |
| mkdirat | 34 | `(dfd: fd, pathname: cstr, mode: mode) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1577 | 1890 |
| mknodat | 33 | `(dfd: fd, filename: cstr, mode: mode, dev: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1589 | 1919 |
| unlinkat | 35 | `(dfd: fd, pathname: cstr, flag: at-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1602 | 1950 |
| symlinkat | 36 | `(oldname: cstr, newdfd: fd, newname: cstr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1614 | 1979 |
| linkat | 37 | `(olddfd: fd, oldname: cstr, newdfd: fd, newname: cstr, %flags: at-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1626 | 2008 |
| renameat2 | 276 | `(olddfd: fd, oldname: cstr, newdfd: fd, newname: cstr, %flags: rename-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1641 | 2041 |
| readlinkat | 78 | `(dfd: fd, pathname: cstr, buf: buf, bufsiz: s32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1656 | 2074 |
| faccessat | 48 | `(dfd: fd, filename: cstr, mode: access-mode) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1670 | 2105 |
| faccessat2 | 439 | `(dfd: fd, filename: cstr, mode: access-mode, %flags: at-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1683 | 2134 |
| chdir | 49 | `(filename: cstr) -> slong` | `(i32) -> i32` |  | lib.rs:1697 | 2165 |
| fchdir | 50 | `(fd: fd) -> slong` | `(i32) -> i32` |  | lib.rs:1707 | 2182 |
| chroot | 51 | `(filename: cstr) -> slong` | `(i32) -> i32` |  | lib.rs:1722 | 2199 |
| fchroot | 472 | `(fd: fd, %flags: u32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:1711 | 2216 |
| getcwd | 17 | `(buf: buf, size: ulong) -> slong` | `(i32 i32) -> i32` | slice(buf, size),returns(u32) | lib.rs:1732 | 2233 |
| fchmod | 52 | `(fd: fd, mode: mode) -> slong` | `(i32 i32) -> i32` |  | lib.rs:1744 | 2255 |
| fchmodat | 53 | `(dfd: fd, filename: cstr, mode: mode) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1755 | 2272 |
| fchmodat2 | 452 | `(dfd: fd, filename: cstr, mode: mode, %flags: at-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1768 | 2301 |
| fchown | 55 | `(fd: fd, user: uid, group: gid) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1781 | 2332 |
| fchownat | 54 | `(dfd: fd, filename: cstr, user: uid, group: gid, flag: at-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1793 | 2354 |
| statx | 291 | `(dfd: fd, filename: cstr, %flags: at-flags, mask: statx-mask, buffer: statx-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1808 | 2387 |
| statfs64 | 43 | `(pathname: cstr, sz: usize, buf: statfs64-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1823 | 2420 |
| fstatfs64 | 44 | `(fd: fd, sz: usize, buf: statfs64-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1835 | 2449 |
| utimensat_time64 | 412 | `(dfd: fd, filename: cstr, utimes: const-kernel-timespec-array, %flags: at-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1847 | 2478 |
| pipe2 | 59 | `(fildes: fd-pair, %flags: open-flags) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4193 | 2509 |
| memfd_create | 279 | `(uname: cstr, %flags: memfd-flags) -> slong` | `(i32 i32) -> i32` | returns(fd) | lib.rs:3825 | 2536 |
| memfd_secret | 447 | `(%flags: u32) -> slong` | `(i32) -> i32` |  | **?** | 2563 |
| name_to_handle_at | 264 | `(dfd: fd, name: cstr, handle: file-handle-ptr, mnt-id: s32-ptr, flag: s32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1917 | 2580 |
| open_by_handle_at | 265 | `(mountdirfd: fd, handle: const-file-handle-ptr, %flags: open-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:1932 | 2613 |
| cachestat | 451 | `(fd: fd, cstat-range: const-cachestat-range-ptr, cstat: cachestat-ptr, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3746 | 2642 |
| file_getattr | 468 | `(dfd: fd, filename: cstr, ufattr: file-attr-ptr, usize: usize, at-flags: at-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1887 | 2673 |
| file_setattr | 469 | `(dfd: fd, filename: cstr, ufattr: const-file-attr-ptr, usize: usize, at-flags: at-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:1902 | 2706 |
| quotactl | 60 | `(cmd: u32, special: cstr, id: qid, addr: void-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1945 | 2739 |
| quotactl_fd | 443 | `(fd: fd, cmd: u32, id: qid, addr: void-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:1958 | 2770 |
| setxattr | 5 | `(pathname: cstr, name: cstr, value: const-buf, size: usize, %flags: xattr-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | slice(value, size) | lib.rs:1971 | 2801 |
| lsetxattr | 6 | `(pathname: cstr, name: cstr, value: const-buf, size: usize, %flags: xattr-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | slice(value, size) | lib.rs:1985 | 2833 |
| fsetxattr | 7 | `(fd: fd, name: cstr, value: const-buf, size: usize, %flags: xattr-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | slice(value, size) | lib.rs:1999 | 2865 |
| getxattr | 8 | `(pathname: cstr, name: cstr, value: buf, size: usize) -> slong` | `(i32 i32 i32 i32) -> i32` | slice(value, size),returns(u32) | lib.rs:2013 | 2897 |
| lgetxattr | 9 | `(pathname: cstr, name: cstr, value: buf, size: usize) -> slong` | `(i32 i32 i32 i32) -> i32` | slice(value, size),returns(u32) | lib.rs:2026 | 2927 |
| fgetxattr | 10 | `(fd: fd, name: cstr, value: buf, size: usize) -> slong` | `(i32 i32 i32 i32) -> i32` | slice(value, size),returns(u32) | lib.rs:2039 | 2957 |
| listxattr | 11 | `(pathname: cstr, %list: buf, size: usize) -> slong` | `(i32 i32 i32) -> i32` | slice(list, size),returns(u32) | lib.rs:2052 | 2987 |
| llistxattr | 12 | `(pathname: cstr, %list: buf, size: usize) -> slong` | `(i32 i32 i32) -> i32` | slice(list, size),returns(u32) | lib.rs:2064 | 3015 |
| flistxattr | 13 | `(fd: fd, %list: buf, size: usize) -> slong` | `(i32 i32 i32) -> i32` | slice(list, size),returns(u32) | lib.rs:2076 | 3043 |
| removexattr | 14 | `(pathname: cstr, name: cstr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2088 | 3071 |
| lremovexattr | 15 | `(pathname: cstr, name: cstr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2100 | 3098 |
| fremovexattr | 16 | `(fd: fd, name: cstr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2112 | 3125 |
| setxattrat | 463 | `(dfd: fd, pathname: cstr, at-flags: at-flags, name: cstr, uargs: const-xattr-args-ptr, usize: usize) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2124 | 3146 |
| getxattrat | 464 | `(dfd: fd, pathname: cstr, at-flags: at-flags, name: cstr, uargs: xattr-args-ptr, usize: usize) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2140 | 3181 |
| listxattrat | 465 | `(dfd: fd, pathname: cstr, at-flags: at-flags, %list: buf, size: usize) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | slice(list, size),returns(u32) | lib.rs:2156 | 3216 |
| removexattrat | 466 | `(dfd: fd, pathname: cstr, at-flags: at-flags, name: cstr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2170 | 3248 |
| epoll_create1 | 20 | `(%flags: epoll-create-flags) -> slong` | `(i32) -> i32` | returns(fd) | lib.rs:4371 | 3279 |
| epoll_ctl | 21 | `(epfd: fd, op: epoll-ctl-op, fd: fd, event: const-epoll-event-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4381 | 3297 |
| epoll_pwait | 22 | `(epfd: fd, events: epoll-event-array, maxevents: s32, timeout: s32, sigmask: const-sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4394 | 3328 |
| epoll_pwait2 | 441 | `(epfd: fd, events: epoll-event-array, maxevents: s32, timeout: const-kernel-timespec-ptr, sigmask: const-sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4412 | 3363 |
| ppoll_time64 | 414 | `(ufds: pollfd-array, nfds: u32, tsp: kernel-timespec-ptr, sigmask: const-sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4341 | 3398 |
| pselect6_time64 | 413 | `(n: s32, inp: kernel-fd-set-ptr, outp: kernel-fd-set-ptr, exp: kernel-fd-set-ptr, tsp: kernel-timespec-ptr, sig: const-sigset-argpack-ptr) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4356 | 3431 |
| eventfd2 | 19 | `(count: u32, %flags: eventfd-flags) -> slong` | `(i32 i32) -> i32` | returns(fd) | lib.rs:4204 | 3466 |
| signalfd4 | 74 | `(ufd: fd, user-mask: const-sigset-ptr, sizemask: usize, %flags: signalfd-flags) -> slong` | `(i32 i32 i32 i32) -> i32` | returns(fd) | lib.rs:3889 | 3493 |
| timerfd_create | 85 | `(clockid: clock-id, %flags: timerfd-flags) -> slong` | `(i32 i32) -> i32` | returns(fd) | lib.rs:3903 | 3524 |
| timerfd_settime64 | 411 | `(ufd: fd, %flags: timerfd-settime-flags, utmr: const-kernel-itimerspec-ptr, otmr: kernel-itimerspec-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3913 | 3551 |
| timerfd_gettime64 | 410 | `(ufd: fd, otmr: kernel-itimerspec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3925 | 3582 |
| inotify_init1 | 26 | `(%flags: inotify-init-flags) -> slong` | `(i32) -> i32` | returns(fd) | lib.rs:2184 | 3609 |
| inotify_add_watch | 27 | `(fd: fd, pathname: cstr, mask: inotify-mask) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2194 | 3627 |
| inotify_rm_watch | 28 | `(fd: fd, wd: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2206 | 3656 |
| fanotify_init | 262 | `(%flags: u32, event-f-flags: u32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:1861 | 3677 |
| fanotify_mark | 263 | `(fanotify-fd: fd, %flags: u32, mask: u64, dfd: fd, pathname: cstr) -> slong` | `(i32 i32 i64 i32 i32) -> i32` |  | lib.rs:1872 | 3699 |
| rt_sigaction | 134 | `(sig: signal, act: const-sigaction-ptr, oact: sigaction-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2781 | 3732 |
| rt_sigprocmask | 135 | `(how: sigprocmask-how, nset: const-sigset-ptr, oset: sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2795 | 3763 |
| rt_sigpending | 136 | `(uset: sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2809 | 3794 |
| rt_sigsuspend | 133 | `(unewset: const-sigset-ptr, sigsetsize: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2820 | 3821 |
| rt_sigtimedwait_time64 | 421 | `(uthese: const-sigset-ptr, uinfo: siginfo-ptr, uts: const-kernel-timespec-ptr, sigsetsize: usize) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2831 | 3848 |
| rt_sigqueueinfo | 138 | `(pid: pid, sig: signal, uinfo: const-siginfo-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2845 | 3879 |
| rt_tgsigqueueinfo | 240 | `(tgid: pid, pid: pid, sig: signal, uinfo: const-siginfo-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2858 | 3908 |
| rt_sigreturn | 139 | `() ` | `()` | noreturn,unsupported | **?** | 3939 |
| sigaltstack | 132 | `(uss: const-sigaltstack-ptr, uoss: sigaltstack-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2872 | 3957 |
| kill | 129 | `(pid: pid, sig: signal) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2883 | 3984 |
| tkill | 130 | `(pid: pid, sig: signal) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2894 | 4001 |
| tgkill | 131 | `(tgid: pid, pid: pid, sig: signal) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2905 | 4018 |
| pidfd_send_signal | 424 | `(pidfd: fd, sig: signal, info: const-siginfo-ptr, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2745 | 4040 |
| restart_syscall | 128 | `() -> slong` | `() -> i32` |  | lib.rs:3884 | 4071 |
| clone | 220 | `(clone-flags: ulong, newsp: uptr, parent-tidptr: s32-ptr, tls: uptr, child-tidptr: s32-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2407 | 4088 |
| clone3 | 435 | `(uargs: const-clone-args-ptr, size: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2422 | 4121 |
| execve | 221 | `(filename: cstr, argv: cstr-array, envp: cstr-array) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2651 | 4148 |
| execveat | 281 | `(fd: fd, filename: cstr, argv: cstr-array, envp: cstr-array, %flags: at-flags) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2665 | 4177 |
| exit | 93 | `(error-code: s32) ` | `(i32)` | noreturn | lib.rs:2271 | 4210 |
| exit_group | 94 | `(error-code: s32) ` | `(i32)` | noreturn | lib.rs:2281 | 4228 |
| waitid | 95 | `(which: idtype, upid: pid, infop: siginfo-ptr, options: wait-options, ru: rusage-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2680 | 4246 |
| set_tid_address | 96 | `(tidptr: s32-ptr) -> slong` | `(i32) -> i32` |  | lib.rs:2291 | 4279 |
| unshare | 97 | `(unshare-flags: ulong) -> slong` | `(i32) -> i32` |  | lib.rs:2433 | 4296 |
| setns | 268 | `(fd: fd, %flags: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2642 | 4313 |
| getpid | 172 | `() -> slong` | `() -> i32` | returns(pid) | lib.rs:2761 | 4330 |
| getppid | 173 | `() -> slong` | `() -> i32` | returns(pid) | lib.rs:3000 | 4347 |
| gettid | 178 | `() -> slong` | `() -> i32` | returns(pid) | lib.rs:2765 | 4364 |
| getpgid | 155 | `(pid: pid) -> slong` | `(i32) -> i32` | returns(pid) | lib.rs:3151 | 4381 |
| setpgid | 154 | `(pid: pid, pgid: pid) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3154 | 4398 |
| getsid | 156 | `(pid: pid) -> slong` | `(i32) -> i32` | returns(pid) | lib.rs:3162 | 4415 |
| setsid | 157 | `() -> slong` | `() -> i32` | returns(pid) | lib.rs:3165 | 4432 |
| pidfd_open | 434 | `(pid: pid, %flags: u32) -> slong` | `(i32 i32) -> i32` | returns(fd) | lib.rs:2734 | 4449 |
| pidfd_getfd | 438 | `(pidfd: fd, fd: fd, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2722 | 4470 |
| process_mrelease | 448 | `(pidfd: fd, %flags: u32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3721 | 4492 |
| kcmp | 272 | `(pid1: pid, pid2: pid, %type: s32, idx1: ulong, idx2: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2708 | 4513 |
| personality | 92 | `(personality: u32) -> slong` | `(i32) -> i32` |  | lib.rs:3207 | 4546 |
| prctl | 167 | `(%option: prctl-option, arg2: ulong, arg3: ulong, arg4: ulong, arg5: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3216 | 4566 |
| ptrace | 117 | `(request: ptrace-request, pid: pid, addr: uptr, data: ulong) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2695 | 4599 |
| process_vm_readv | 270 | `(pid: pid, lvec: const-iovec-array, liovcnt: ulong, rvec: const-iovec-array, riovcnt: ulong, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3665 | 4630 |
| process_vm_writev | 271 | `(pid: pid, lvec: const-iovec-array, liovcnt: ulong, rvec: const-iovec-array, riovcnt: ulong, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3680 | 4665 |
| seccomp | 277 | `(op: u32, %flags: u32, uargs: void-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3230 | 4700 |
| rseq | 293 | `(rseq: void-ptr, rseq-len: u32, %flags: s32, sig: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4223 | 4729 |
| rseq_slice_yield | 471 | `() -> slong` | `() -> i32` |  | lib.rs:4215 | 4760 |
| set_robust_list | 99 | `(head: robust-list-head-ptr, len: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2301 | 4777 |
| get_robust_list | 100 | `(pid: s32, head-ptr: robust-list-head-ptr-ptr, len-ptr: usize-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2312 | 4804 |
| getuid | 174 | `() -> slong` | `() -> i32` |  | lib.rs:3003 | 4833 |
| geteuid | 175 | `() -> slong` | `() -> i32` |  | lib.rs:3006 | 4850 |
| getgid | 176 | `() -> slong` | `() -> i32` |  | lib.rs:3009 | 4867 |
| getegid | 177 | `() -> slong` | `() -> i32` |  | lib.rs:3012 | 4884 |
| setuid | 146 | `(uid: uid) -> slong` | `(i32) -> i32` |  | lib.rs:3015 | 4901 |
| setgid | 144 | `(gid: gid) -> slong` | `(i32) -> i32` |  | lib.rs:3020 | 4918 |
| setreuid | 145 | `(ruid: uid, euid: uid) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3025 | 4935 |
| setregid | 143 | `(rgid: gid, egid: gid) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3035 | 4956 |
| setresuid | 147 | `(ruid: uid, euid: uid, suid: uid) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3049 | 4977 |
| getresuid | 148 | `(ruidp: uid-ptr, euidp: uid-ptr, suidp: uid-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3079 | 5000 |
| setresgid | 149 | `(rgid: gid, egid: gid, sgid: gid) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3064 | 5029 |
| getresgid | 150 | `(rgidp: gid-ptr, egidp: gid-ptr, sgidp: gid-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3090 | 5052 |
| setfsuid | 151 | `(uid: uid) -> slong` | `(i32) -> i32` |  | lib.rs:3101 | 5081 |
| setfsgid | 152 | `(gid: gid) -> slong` | `(i32) -> i32` |  | lib.rs:3106 | 5098 |
| getgroups | 158 | `(gidsetsize: s32, grouplist: gid-array) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3111 | 5115 |
| setgroups | 159 | `(gidsetsize: s32, grouplist: const-gid-array) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3121 | 5142 |
| capget | 90 | `(header: user-cap-header-ptr, dataptr: user-cap-data-array) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3131 | 5169 |
| capset | 91 | `(header: user-cap-header-ptr, data: const-user-cap-data-array) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3141 | 5196 |
| sched_setparam | 118 | `(pid: pid, param: const-sched-param-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3440 | 5223 |
| sched_getparam | 121 | `(pid: pid, param: sched-param-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3450 | 5250 |
| sched_setscheduler | 119 | `(pid: pid, policy: sched-policy, param: const-sched-param-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3428 | 5273 |
| sched_getscheduler | 120 | `(pid: pid) -> slong` | `(i32) -> i32` |  | lib.rs:3419 | 5302 |
| sched_setattr | 274 | `(pid: pid, uattr: sched-attr-ptr, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3460 | 5319 |
| sched_getattr | 275 | `(pid: pid, uattr: sched-attr-ptr, usize: u32, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3471 | 5348 |
| sched_setaffinity | 122 | `(pid: pid, len: u32, user-mask-ptr: ulong-array) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3523 | 5379 |
| sched_getaffinity | 123 | `(pid: pid, len: u32, user-mask-ptr: ulong-array) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3512 | 5408 |
| sched_yield | 124 | `() -> slong` | `() -> i32` |  | lib.rs:3416 | 5437 |
| sched_get_priority_max | 125 | `(policy: sched-policy) -> slong` | `(i32) -> i32` |  | lib.rs:3484 | 5454 |
| sched_get_priority_min | 126 | `(policy: sched-policy) -> slong` | `(i32) -> i32` |  | lib.rs:3493 | 5474 |
| sched_rr_get_interval_time64 | 423 | `(pid: pid, interval: kernel-timespec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3502 | 5494 |
| getpriority | 141 | `(which: prio-which, who: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3566 | 5521 |
| setpriority | 140 | `(which: prio-which, who: s32, niceval: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3576 | 5542 |
| getrusage | 165 | `(who: rusage-who, ru: rusage-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3380 | 5564 |
| prlimit64 | 261 | `(pid: pid, %resource: rlimit-resource, new-rlim: const-rlimit64-ptr, old-rlim: rlimit64-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3368 | 5587 |
| times | 153 | `(tbuf: tms-ptr) -> slong` | `(i32) -> i32` |  | lib.rs:3390 | 5618 |
| ioprio_set | 30 | `(which: s32, who: s32, ioprio: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3545 | 5635 |
| ioprio_get | 31 | `(which: s32, who: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3556 | 5657 |
| getcpu | 168 | `(cpup: u32-ptr, nodep: u32-ptr, unused: void-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3534 | 5678 |
| sysinfo | 179 | `(info: sysinfo-ptr) -> slong` | `(i32) -> i32` |  | lib.rs:3397 | 5707 |
| uname | 160 | `(name: new-utsname-ptr) -> slong` | `(i32) -> i32` |  | lib.rs:3168 | 5724 |
| sethostname | 161 | `(name: const-buf, len: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3187 | 5741 |
| setdomainname | 162 | `(name: const-buf, len: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3197 | 5762 |
| umask | 166 | `(mask: s32) -> slong` | `(i32) -> i32` |  | lib.rs:1740 | 5784 |
| getrandom | 278 | `(ubuf: buf, len: usize, %flags: grnd-flags) -> slong` | `(i32 i32 i32) -> i32` | slice(ubuf, len),returns(u32) | lib.rs:3406 | 5801 |
| membarrier | 283 | `(cmd: membarrier-cmd, %flags: membarrier-cmd-flags, cpu-id: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3587 | 5829 |
| futex_time64 | 422 | `(uaddr: u32-ptr, op: futex-op, val: u32, utime: ulong, uaddr2: u32-ptr, val3: u32) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2326 | 5858 |
| futex_waitv | 449 | `(waiters: const-futex-waitv-array, nr-futexes: u32, %flags: u32, timeout: kernel-timespec-ptr, clockid: clock-id) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2346 | 5893 |
| futex_wake | 454 | `(uaddr: u32-ptr, mask: ulong, nr: s32, %flags: futex2-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2361 | 5926 |
| futex_wait | 455 | `(uaddr: u32-ptr, val: ulong, mask: ulong, %flags: futex2-flags, timeout: kernel-timespec-ptr, clockid: clock-id) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2375 | 5957 |
| futex_requeue | 456 | `(waiters: const-futex-waitv-array, %flags: u32, nr-wake: s32, nr-requeue: s32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2391 | 5992 |
| brk | 214 | `(brk: uptr) -> slong` | `(i32) -> i32` |  | lib.rs:3598 | 6023 |
| mmap | 222 | `(addr: uptr, len: ulong, prot: prot-flags, %flags: map-flags, fd: fd, offset: loff) -> slong` | `(i32 i32 i32 i32 i32 i64) -> i32` | returns(uptr) | lib.rs:3601 | 6040 |
| munmap | 215 | `(addr: uptr, len: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3616 | 6075 |
| mremap | 216 | `(addr: uptr, old-len: ulong, new-len: ulong, %flags: mremap-flags, new-addr: uptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3626 | 6092 |
| mprotect | 226 | `(start: uptr, len: usize, prot: prot-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3640 | 6125 |
| pkey_mprotect | 288 | `(start: uptr, len: usize, prot: prot-flags, pkey: s32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | **?** | 6154 |
| pkey_alloc | 289 | `(%flags: ulong, init-val: ulong) -> slong` | `(i32 i32) -> i32` |  | **?** | 6185 |
| pkey_free | 290 | `(pkey: s32) -> slong` | `(i32) -> i32` |  | **?** | 6206 |
| msync | 227 | `(start: uptr, len: usize, %flags: msync-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3770 | 6223 |
| madvise | 233 | `(start: uptr, len-in: usize, behavior: madvise-advice) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3651 | 6252 |
| process_madvise | 440 | `(pidfd: fd, vec: const-iovec-array, vlen: usize, behavior: madvise-advice, %flags: u32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3732 | 6281 |
| mincore | 232 | `(start: uptr, len: usize, vec: buf) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3759 | 6314 |
| mlock | 228 | `(start: uptr, len: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3781 | 6343 |
| mlock2 | 284 | `(start: uptr, len: usize, %flags: mlock-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3792 | 6360 |
| munlock | 229 | `(start: uptr, len: usize) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3803 | 6389 |
| mlockall | 230 | `(%flags: mcl-flags) -> slong` | `(i32) -> i32` |  | lib.rs:3813 | 6410 |
| munlockall | 231 | `() -> slong` | `() -> i32` |  | lib.rs:3822 | 6427 |
| remap_file_pages | 234 | `(start: uptr, size: ulong, prot: ulong, pgoff: ulong, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3695 | 6444 |
| mbind | 235 | `(start: uptr, len: ulong, mode: ulong, nmask: const-ulong-array, maxnode: ulong, %flags: u32) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | **?** | 6477 |
| get_mempolicy | 236 | `(policy: s32-ptr, nmask: ulong-array, maxnode: ulong, addr: uptr, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | **?** | 6512 |
| set_mempolicy | 237 | `(mode: s32, nmask: const-ulong-array, maxnode: ulong) -> slong` | `(i32 i32 i32) -> i32` |  | **?** | 6545 |
| set_mempolicy_home_node | 450 | `(start: uptr, len: ulong, home-node: ulong, %flags: ulong) -> slong` | `(i32 i32 i32 i32) -> i32` |  | **?** | 6574 |
| migrate_pages | 238 | `(pid: pid, maxnode: ulong, old-nodes: const-ulong-array, new-nodes: const-ulong-array) -> slong` | `(i32 i32 i32 i32) -> i32` |  | **?** | 6605 |
| move_pages | 239 | `(pid: pid, nr-pages: ulong, pages: const-uptr-array, nodes: const-s32-array, status: s32-array, %flags: s32) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | **?** | 6636 |
| mseal | 462 | `(start: uptr, len: usize, %flags: ulong) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3710 | 6671 |
| map_shadow_stack | 453 | `(addr: uptr, size: ulong, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` | unsupported | **?** | 6694 |
| userfaultfd | 282 | `(%flags: s32) -> slong` | `(i32) -> i32` |  | **?** | 6718 |
| clock_gettime64 | 403 | `(which-clock: clock-id, tp: kernel-timespec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3835 | 6735 |
| clock_settime64 | 404 | `(which-clock: clock-id, tp: const-kernel-timespec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3851 | 6762 |
| clock_getres_time64 | 406 | `(which-clock: clock-id, tp: kernel-timespec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3843 | 6789 |
| clock_nanosleep_time64 | 407 | `(which-clock: clock-id, %flags: timer-flags, rqtp: const-kernel-timespec-ptr, rmtp: kernel-timespec-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3871 | 6816 |
| clock_adjtime64 | 405 | `(which-clock: clock-id, utx: kernel-timex-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3861 | 6847 |
| getitimer | 102 | `(which: itimer-which, value: kernel-old-itimerval-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2929 | 6874 |
| setitimer | 103 | `(which: itimer-which, value: const-kernel-old-itimerval-ptr, ovalue: kernel-old-itimerval-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2917 | 6901 |
| timer_create | 107 | `(which-clock: clock-id, timer-event-spec: const-sigevent-ptr, created-timer-id: timer-id-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2940 | 6930 |
| timer_settime64 | 409 | `(timer-id: timer-id, %flags: timer-flags, new-setting: const-kernel-itimerspec-ptr, old-setting: kernel-itimerspec-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2953 | 6959 |
| timer_gettime64 | 408 | `(timer-id: timer-id, setting: kernel-itimerspec-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2967 | 6990 |
| timer_getoverrun | 109 | `(timer-id: timer-id) -> slong` | `(i32) -> i32` |  | lib.rs:2978 | 7017 |
| timer_delete | 111 | `(timer-id: timer-id) -> slong` | `(i32) -> i32` |  | lib.rs:2988 | 7037 |
| socket | 198 | `(family: address-family, %type: s32, protocol: s32) -> slong` | `(i32 i32 i32) -> i32` | returns(fd) | lib.rs:4432 | 7054 |
| socketpair | 199 | `(family: address-family, %type: s32, protocol: s32, usockvec: fd-pair) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4444 | 7077 |
| bind | 200 | `(fd: fd, umyaddr: const-sockaddr-ptr, addrlen: socklen) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4458 | 7108 |
| listen | 201 | `(fd: fd, backlog: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4470 | 7137 |
| accept | 202 | `(fd: fd, upeer-sockaddr: sockaddr-ptr, upeer-addrlen: socklen-ptr) -> slong` | `(i32 i32 i32) -> i32` | returns(fd) | lib.rs:4481 | 7158 |
| accept4 | 242 | `(fd: fd, upeer-sockaddr: sockaddr-ptr, upeer-addrlen: socklen-ptr, %flags: socket-flags) -> slong` | `(i32 i32 i32 i32) -> i32` | returns(fd) | lib.rs:4495 | 7187 |
| connect | 203 | `(fd: fd, uservaddr: const-sockaddr-ptr, addrlen: socklen) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4509 | 7218 |
| getsockname | 204 | `(fd: fd, usockaddr: sockaddr-ptr, usockaddr-len: socklen-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4521 | 7247 |
| getpeername | 205 | `(fd: fd, usockaddr: sockaddr-ptr, usockaddr-len: socklen-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4534 | 7276 |
| sendto | 206 | `(fd: fd, buff: const-buf, len: usize, %flags: msg-flags, addr: const-sockaddr-ptr, addr-len: socklen) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` | slice(buff, len),returns(u32) | lib.rs:4547 | 7305 |
| recvfrom | 207 | `(fd: fd, ubuf: buf, size: usize, %flags: msg-flags, addr: sockaddr-ptr, addr-len: socklen-ptr) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` | slice(ubuf, size),returns(u32) | lib.rs:4562 | 7339 |
| setsockopt | 208 | `(fd: fd, level: socket-level, optname: s32, optval: const-buf, optlen: socklen) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | slice(optval, optlen) | lib.rs:4577 | 7373 |
| getsockopt | 209 | `(fd: fd, level: socket-level, optname: s32, optval: buf, optlen: socklen-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4591 | 7405 |
| shutdown | 210 | `(fd: fd, how: shutdown-how) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4606 | 7438 |
| sendmsg | 211 | `(fd: fd, msg: const-user-msghdr-ptr, %flags: msg-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4617 | 7455 |
| recvmsg | 212 | `(fd: fd, msg: user-msghdr-ptr, %flags: msg-flags) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4629 | 7484 |
| sendmmsg | 269 | `(fd: fd, mmsg: mmsghdr-array, vlen: u32, %flags: msg-flags) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4641 | 7513 |
| recvmmsg_time64 | 417 | `(fd: fd, mmsg: mmsghdr-array, vlen: u32, %flags: msg-flags, timeout: kernel-timespec-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4654 | 7544 |
| msgget | 186 | `(key: key, msgflg: s32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3938 | 7577 |
| msgctl | 187 | `(msqid: s32, cmd: s32, buf: msqid64-ds-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3949 | 7598 |
| msgrcv | 188 | `(msqid: s32, msgp: msgbuf-ptr, msgsz: usize, msgtyp: slong, msgflg: s32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3961 | 7627 |
| msgsnd | 189 | `(msqid: s32, msgp: const-msgbuf-ptr, msgsz: usize, msgflg: s32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3979 | 7660 |
| semget | 190 | `(key: key, nsems: s32, semflg: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3993 | 7691 |
| semctl | 191 | `(semid: s32, semnum: s32, cmd: s32, arg: ulong) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4005 | 7713 |
| semop | 193 | `(semid: s32, tsops: const-sembuf-array, nsops: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4018 | 7736 |
| semtimedop_time64 | 420 | `(semid: s32, tsops: const-sembuf-array, nsops: u32, timeout: const-kernel-timespec-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4032 | 7765 |
| shmget | 194 | `(key: key, size: usize, shmflg: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4050 | 7796 |
| shmctl | 195 | `(shmid: s32, cmd: s32, buf: shmid64-ds-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4062 | 7818 |
| shmat | 196 | `(shmid: s32, shmaddr: uptr, shmflg: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4074 | 7847 |
| shmdt | 197 | `(shmaddr: uptr) -> slong` | `(i32) -> i32` |  | lib.rs:4086 | 7869 |
| mq_open | 180 | `(u-name: cstr, oflag: open-flags, mode: mode, u-attr: const-mq-attr-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4096 | 7886 |
| mq_unlink | 181 | `(u-name: cstr) -> slong` | `(i32) -> i32` |  | lib.rs:4109 | 7917 |
| mq_timedsend_time64 | 418 | `(mqdes: mqd, u-msg-ptr: const-buf, msg-len: usize, msg-prio: u32, u-abs-timeout: const-kernel-timespec-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4119 | 7934 |
| mq_timedreceive_time64 | 419 | `(mqdes: mqd, u-msg-ptr: buf, msg-len: usize, u-msg-prio: u32-ptr, u-abs-timeout: const-kernel-timespec-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4142 | 7967 |
| mq_notify | 184 | `(mqdes: mqd, u-notification: const-sigevent-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4167 | 8000 |
| mq_getsetattr | 185 | `(mqdes: mqd, u-mqstat: const-mq-attr-ptr, u-omqstat: mq-attr-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4178 | 8027 |
| io_setup | 0 | `(nr-events: u32, ctxp: aio-context-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4237 | 8056 |
| io_destroy | 1 | `(ctx: aio-context) -> slong` | `(i32) -> i32` |  | lib.rs:4248 | 8083 |
| io_submit | 2 | `(ctx-id: aio-context, nr: slong, iocbpp: const-iocb-ptr-array) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4258 | 8100 |
| io_cancel | 3 | `(ctx-id: aio-context, iocb: iocb-ptr, %result: io-event-ptr) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:4270 | 8129 |
| io_pgetevents_time64 | 416 | `(ctx-id: aio-context, min-nr: slong, nr: slong, events: io-event-array, timeout: kernel-timespec-ptr, usig: const-aio-sigset-ptr) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4282 | 8158 |
| io_uring_setup | 425 | `(entries: u32, params: io-uring-params-ptr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:4299 | 8193 |
| io_uring_enter | 426 | `(fd: fd, to-submit: u32, min-complete: u32, %flags: u32, argp: const-void-ptr, argsz: usize) -> slong` | `(i32 i32 i32 i32 i32 i32) -> i32` |  | lib.rs:4311 | 8220 |
| io_uring_register | 427 | `(fd: fd, opcode: u32, arg: void-ptr, nr-args: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:4327 | 8255 |
| mount | 40 | `(dev-name: cstr, dir-name: cstr, %type: cstr, %flags: mount-flags, data: const-void-ptr) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2459 | 8286 |
| umount2 | 39 | `(name: cstr, %flags: umount-flags) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2474 | 8319 |
| pivot_root | 41 | `(new-root: cstr, put-old: cstr) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2485 | 8346 |
| open_tree | 428 | `(dfd: fd, filename: cstr, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2539 | 8373 |
| open_tree_attr | 467 | `(dfd: fd, filename: cstr, %flags: u32, uattr: const-mount-attr-ptr, usize: usize) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2511 | 8402 |
| move_mount | 429 | `(from-dfd: fd, from-pathname: cstr, to-dfd: fd, to-pathname: cstr, %flags: u32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2551 | 8435 |
| fsopen | 430 | `(fs-name: cstr, %flags: u32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:2566 | 8468 |
| fsconfig | 431 | `(fd: fd, cmd: u32, key: cstr, value: const-void-ptr, aux: s32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2577 | 8490 |
| fsmount | 432 | `(fs-fd: fd, %flags: u32, attr-flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2591 | 8523 |
| fspick | 433 | `(dfd: fd, path: cstr, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2603 | 8552 |
| mount_setattr | 442 | `(dfd: fd, path: cstr, %flags: at-flags, uattr: const-mount-attr-ptr, usize: usize) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:2496 | 8581 |
| statmount | 457 | `(req: const-mnt-id-req-ptr, buf: void-ptr, bufsize: usize, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2615 | 8614 |
| listmount | 458 | `(req: const-mnt-id-req-ptr, mnt-ids: u64-array, nr-mnt-ids: usize, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2628 | 8645 |
| listns | 470 | `(req: const-ns-id-req-ptr, ns-ids: u64-array, nr-ns-ids: usize, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:2526 | 8676 |
| landlock_create_ruleset | 444 | `(attr: const-landlock-ruleset-attr-ptr, size: usize, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3242 | 8707 |
| landlock_add_rule | 445 | `(ruleset-fd: fd, rule-type: s32, rule-attr: const-void-ptr, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3255 | 8736 |
| landlock_restrict_self | 446 | `(ruleset-fd: fd, %flags: u32) -> slong` | `(i32 i32) -> i32` |  | lib.rs:3269 | 8767 |
| lsm_get_self_attr | 459 | `(attr: u32, ctx: lsm-ctx-ptr, size: u32-ptr, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3327 | 8790 |
| lsm_set_self_attr | 460 | `(attr: u32, ctx: const-lsm-ctx-ptr, size: u32, %flags: u32) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3341 | 8821 |
| lsm_list_modules | 461 | `(ids: u64-array, size: u32-ptr, %flags: u32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:3355 | 8852 |
| add_key | 217 | `(%type: cstr, description: cstr, payload: const-void-ptr, plen: usize, ringid: key-serial) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3281 | 8881 |
| request_key | 218 | `(%type: cstr, description: cstr, callout-info: cstr, destringid: key-serial) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3297 | 8914 |
| keyctl | 219 | `(%option: s32, arg2: ulong, arg3: ulong, arg4: ulong, arg5: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | lib.rs:3312 | 8945 |
| bpf | 280 | `(cmd: s32, uattr: void-ptr, size: u32, uattr-common: void-ptr, size-common: u32) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | **?** | 8978 |
| perf_event_open | 241 | `(attr-uptr: void-ptr, pid: pid, cpu: s32, group-fd: fd, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` |  | **?** | 9011 |
| reboot | 142 | `(magic1: s32, magic2: s32, cmd: reboot-cmd, arg: void-ptr) -> slong` | `(i32 i32 i32 i32) -> i32` |  | lib.rs:3175 | 9044 |
| acct | 89 | `(name: cstr) -> slong` | `(i32) -> i32` |  | lib.rs:2443 | 9075 |
| swapon | 224 | `(specialfile: cstr, swap-flags: s32) -> slong` | `(i32 i32) -> i32` |  | **?** | 9092 |
| swapoff | 225 | `(specialfile: cstr) -> slong` | `(i32) -> i32` |  | **?** | 9119 |
| syslog | 116 | `(%type: s32, buf: buf, len: s32) -> slong` | `(i32 i32 i32) -> i32` |  | lib.rs:2447 | 9136 |
| vhangup | 58 | `() -> slong` | `() -> i32` |  | lib.rs:3662 | 9158 |
| kexec_load | 104 | `(entry: uptr, nr-segments: ulong, segments: const-kexec-segment-array, %flags: ulong) -> slong` | `(i32 i32 i32 i32) -> i32` | unsupported | **?** | 9175 |
| kexec_file_load | 294 | `(kernel-fd: fd, initrd-fd: fd, cmdline-len: ulong, cmdline-ptr: cstr, %flags: ulong) -> slong` | `(i32 i32 i32 i32 i32) -> i32` | unsupported | **?** | 9206 |
| init_module | 105 | `(umod: const-buf, len: ulong, uargs: cstr) -> slong` | `(i32 i32 i32) -> i32` | unsupported | **?** | 9239 |
| finit_module | 273 | `(fd: fd, uargs: cstr, %flags: s32) -> slong` | `(i32 i32 i32) -> i32` | unsupported | **?** | 9268 |
| delete_module | 106 | `(name-user: cstr, %flags: u32) -> slong` | `(i32 i32) -> i32` | unsupported | **?** | 9292 |

## 4. Fact sheets: the 19 custom imports

Legend: **Purpose / Signature / As implemented / Guest callers / Smells**. "Smell" is a lead, not a verdict. Errno names are what the host returns today.

### 4.1 `startup_size`, `startup_get` (process startup)

* **Purpose:** replace the initial stack Linux builds at `execve` (argc, argv, envp, auxv, strings) for a process whose entry is `_start`.
* **Signature:** `startup_size() -> u32`; `startup_get(buf, len: usize) -> s32`.
* **As implemented:** `startup_size` = `Startup::size()` rounded to 16, `E2BIG` if > u32 (`startup.rs`), but the shim casts to `i32` so an error is delivered as a negative number to a function documented to return a size. `startup_get`: `EINVAL` if `buf` is not 16-aligned (undocumented; ext.wit only documents `len < size`), `EINVAL` if `len` short; writes a fresh 16 random bytes (`AT_RANDOM`) on every call, and sets `process.auxv` (what `/proc/self/auxv`/`PR_GET_AUXV` show) from the last call. Auxv emitted: `AT_PAGESZ=65536, AT_CLKTCK=100, AT_HWCAP=0, AT_RSEQ_FEATURE_SIZE, AT_RSEQ_ALIGN`, identity entries, `AT_FLAGS`, `AT_RANDOM`, optional execfd/`AT_EXECFN`, `AT_NULL`. Words are `ulong` (4 bytes).
* **Callers:** `guest/libc/crt/wasm32/crt1.c:36,46` (stack buffer if `<= STARTUP_STACK_MAX`, else `mmap`); trap on failure. v1 adapter has its own startup (`v1-adapter/src/calls/startup.rs`).
* **Smells:** (a) result-type inconsistency (`u32` / `s32` vs `slong`); (b) two-call protocol with no atomicity (argv/env/identity are re-read under locks each time; fine only because libc calls them once before any thread); (c) block layout versioned only by "prose"; no flags/reserved args, so adding e.g. a vDSO-less `AT_SYSINFO`/`AT_PLATFORM`, `AT_HWCAP2` or wasm feature bits is "free" (auxv is open-ended) but adding another block (e.g. credentials/namespace info) would need a new import; (d) hidden alignment requirement; (e) wasm64 would need 8-byte words — ext.wit says "ulong-sized", so it follows the pointer-sized alias; (f) doc/impl gap about `AT_HWCAP` (§1.2 L8).

### 4.2 `thread_spawn`

* **Purpose:** start a task sharing the caller's memory on a new instance (thread, or a new process sharing memory via `CLONE_VM` without `CLONE_VFORK`), since a wasm import cannot return twice with a new stack.
* **Signature:** `(flags: ulong, start-arg: uptr, parent-tid: s32-ptr, tls: uptr, child-tid: s32-ptr) -> slong` (new tid/pid or `-errno`).
* **As implemented:** `Kernel::sys_thread_spawn` (`thread.rs:280`): without `CLONE_THREAD` requires `CLONE_VM` (else `EINVAL`) and goes through `kernel_clone` with `exit_signal = flags & CSIGNAL`, `pidfd = parent_tid.addr()`, `stack: 0`, `start_arg: Some(..)`; with `CLONE_THREAD` checks `copy_process` order (`CLONE_SIGHAND`, `CLONE_VM`), `THREAD` ⊆ flags ⊆ `THREAD|THREAD_OPTIONAL`, pid-ns, `nproc`/`threads-max` (`EAGAIN`), cgroup fork, exit/exec race (`EINTR`), loader admission (`RestartNoIntr` during a dlopen). The host then instantiates the module on the shared memory and calls `wasixv2_thread_start(tid, start_arg)`; entry must not return; return/trap ⇒ group fault (`EntryReturn::Fault`).
* **Guest callers:** `guest/libc/src/thread/wasm32/clone.c` `__clone` (for `CLONE_VM` without `CLONE_VFORK`), via `pthread_create`; v1 adapter `thread_spawn_v2`.
* **Smells:** (a) **overlap with `clone`/`clone3`** — the ABI forks the "clone" concept into three entry points with different supported flag subsets; `clone3`-only features (64-bit flags, `set_tid`, `cgroup`, `pidfd` output pointer, `exit_signal` field, `stack`/`stack_size`) are unreachable for threads; (b) `flags: ulong` is 32-bit: `CLONE_CLEAR_SIGHAND`/`CLONE_INTO_CGROUP` (bits ≥ 32) cannot be expressed; (c) no `newsp` (replaced by guest-defined `start-arg`), no `size`/reserved extension point; (d) `parent-tid` aliases the pidfd slot for `CLONE_PIDFD` processes (`pidfd: parent_tid.addr()`; Linux's `clone` returns `EINVAL` when `CLONE_PIDFD` and `CLONE_PARENT_SETTID` are both set; whether `thread_spawn` rejects that combination was not verified); (e) **`start-arg` layout is not opaque in practice**: dylink reads `start_block.tls_base` at offset 20 (`policy.rs:212-217`) and libc's asm entry reads offset 0 for the stack; a different libc (or ABI version) must replicate this; (f) entry export name/signature (`wasixv2_thread_start(i32,i32)`) only in prose; (g) `tls`/`start-arg` are `uptr` (wasm64 widening) but the start block field offsets are hard-coded 32-bit; (h) fork + threads: the child of an asyncify fork rewinds into "that thread's entry point (`_start` or `wasixv2_thread_start`)" (execution.md); (i) returning from entry faults the whole thread group (documented, matches "returns twice" caveat but differs from `pthread` start routine semantics).

### 4.3 `signal_callback_register`

* **Purpose:** tell the host which function-table slot is libc's signal trampoline so signals can be delivered on return-to-guest.
* **Signature:** `(callback: u32) -> slong`.
* **As implemented:** stores `trampoline = Some(callback)` in the thread-group signal state (`signal.rs:3064`), no validation, returns 0. Inherited by threads and fork children; cleared by `execve` (`signal.rs:686`). Delivery (`exec/src/signal.rs`): host writes `ucontext_t` (816 bytes, 16-aligned) + `siginfo_t` (128) below `__stack_pointer − 128` (or at top of `sigaltstack`), calls `trampoline(signo, info, uctx)`, then reads mask (`uc_sigmask` @20) and `__stack_pointer`/`__tls_base` (slots 2,3) and restart (slot 4) back; slot 5 = handler param count 0..3; slots 6-15 reserved/zero, 16-31 guest-owned.
* **Guest callers:** `guest/libc/src/signal/wasm32/sigtramp.c` (`__wasm_signal_init`, called from `crt1.c`).
* **Smells:** (a) the host trusts guest-memory-resident `ucontext` slots (handler may rewrite `__stack_pointer`, `__tls_base`) — by design but it is a privilege-free ABI where a handler can change what the host resets globals to; (b) the table index is validated only at delivery (a bad index = fault); not validated at registration, and there is **no unregister/query** (Linux `rt_sigaction` semantics are separate); (c) thread-group wide, but each thread instance has its own table in dynamic images — works because slots are kept identical; (d) frame layout is 32-bit (`ulong` slots) and riscv32-shaped; wasm64 would need a different `ucontext` (nothing versions it); (e) uses reserved slots 6-15 as the only forward-compat mechanism; (f) `rt_sigreturn` import exists but is `@unsupported` — a trap — i.e. dead import kept for table completeness; (g) fork from a signal handler is `ENOSYS`, `siglongjmp` out of handler "leaves the mask to siglongjmp" (documented); (h) delivery only at syscall return in the sys engine (compat table).

### 4.4 `call_dynamic`, `reflect_signature` (function tables)

* **Purpose:** libffi-style call through a table index whose signature is known only at run time; read a table entry's signature.
* **Signature:** see 3.1 (E5, E6). Value encoding: little-endian packed, i32/f32 4 B, i64/f64 8 B, v128 16 B; `wasm-value-type` u8 = i32:0, i64:1, f32:2, f64:3, v128:4 (v1 numbering). `reflection-result` {u8 cacheable @0, u16 arguments @2, u16 results @4}, size 6 align 2.
* **As implemented (`exec/src/function.rs`):** function looked up in the **calling store's** table export (`__wasix_exec_table` or `__indirect_function_table`; `EOPNOTSUPP` if none, `EINVAL` if slot empty/OOB). `call_dynamic`: unknown flag bits `EINVAL`; strict: `values_len == sig` and (v2 default) `results_len == sig` checked *before* the call; lax: missing args zero, partial trailing field skipped, extra ignored, results truncated whole-field-or-not depending on policy and **tail zeroed** (v2) or not (v1 policy: `strict_results_before_call=false, zero_result_tail=false, whole_result_fields=true`); callee traps/exceptions/`longjmp` pass through (`GuestUnwind`); v128 `EOPNOTSUPP` under the JS engine. `reflect_signature`: on lookup failure writes `{cacheable, 0, 0}` to `result` then returns the error; on too-small buffers writes `result` then `EOVERFLOW`; `arguments`/`results` counts are `u16` (`EOVERFLOW`).
* **Guest callers:** compat-libc `wasix_function.c` (`wasix_call_dynamic`, `wasix_reflect_signature`) for libffi ports; `guest/libc` itself does not declare these.
* **Smells:** (a) **same import, three behaviours** (v1 policy vs v2 strict vs v2 lax) selected by the adapter, not by flags; the semantic differences (zero-tail, whole-field truncation, strict-before-call) are invisible in the signature; (b) lax mode is deliberately UB-compatible ("native calling conventions as far as wasm allows"), so wrong-arity callers silently get zeros; (c) `cacheable` is effectively always 0 for static modules (no toolchain emits `__wasix_exec_table_stable`; v1 fixtures expect true — known expected failures, execution.md); (d) cached `FunctionType` per call; races with concurrent table writes by closures in other threads mitigated by capturing the `Function` before releasing the store; (e) `function: u32` is a *table index*, not an address — documented, but the same word type as `uptr` elsewhere; (f) `reflect_signature` has no "table id" arg: multi-table modules unsupported; (g) argument/result counts `u16`, lengths `usize`; compat-libc narrows lengths to `uint16_t`; (h) error code selection `EINVAL`/`EOPNOTSUPP`/`ENOSYS` (when the exec layer provides no function capability or `caller.abi()` is missing) overlaps.

### 4.5 `closure_allocate`, `closure_prepare`, `closure_free`

* **Purpose:** libffi closures: a callable table slot whose body packs its args and calls a guest `backing(values, results, env)`.
* **Signature:** see E7-E9.
* **As implemented:** only the dylink `Image` ABI implements them (`dylink/src/runtime/{mod.rs:1880-1930, closures.rs}`): per-function-type pools of host-generated stub modules (batch size 100, 8-byte descriptor per stub, `closures.rs:9-10`), allocated via the all-store loader transaction (`mutate_closure`) so the slot is written in *every* thread's table; `closure_prepare` may be repeated with another signature; calling an unprepared closure traps (documented); `closure_free` returns the stub (`EINVAL` if not an allocated closure; v1 adapter makes it idempotent). Base `Wasixv2Instance` has no override ⇒ `EOPNOTSUPP` for a non-dynamic module (kernel `ENOSYS` only if `caller.functions()` is absent).
* **Guest callers:** compat-libc `wasix_function.c` (`wasix_closure_*`), libffi ports; `RestartNoIntr` when a loader round is pending (`closures.rs:560`).
* **Smells:** (a) availability depends on **dynamic linking** (not in any WIT doc); statically linked libffi consumers get `EOPNOTSUPP`; (b) `closure_prepare` is a *global stop-the-world* operation (all threads parked, `RestartNoIntr` loops) per closure — performance and signal-restart hazards; (c) `backing`, `closure` are bare `u32` table indices while `env` is `uptr`; pointer-vs-index typing is only in prose; (d) `closure` may be re-prepared without freeing — no ownership/generation, use-after-free of a slot is "traps"; (e) errno inconsistency: ENOMEM (`try_reserve`), EINVAL, `EAGAIN→restart`; (f) the `RestartNoIntr` convention leaks loader state into a "function table" API; (g) pool batches compiled lazily — latency; (h) the closure *stub signature* set limited to wasm-value-types 0..4 (no reference types; fine).

### 4.6 `checkpoint`

* **Purpose:** guest-triggered process checkpoint (asyncify stack + memory + kernel state), "returns 0 when taken, 1 when resumed".
* **Signature:** `() -> slong`. **As implemented:** nothing; kernel default `ENOSYS`. `wlk-checkpoint`, `wlk-record`, `wlk-policy` crates are empty placeholders (abi-and-codegen.md, compatibility.md).
* **Callers:** none in-tree (no C declaration; ext.wit refers to `wasix_proc_checkpoint()` which is absent). v1 `proc_snapshot` returns `NOTSUP`.
* **Smells:** dead import with a fully specified (but unimplementable-today) contract: return values 0/1 (non-errno positive), `-EINVAL` for uninstrumented frames, `-ENOSYS` when "embedder has not enabled"; once checkpointing is designed (journal/CRIU, fd table, net sockets) the signature (no flags, no id, no target path/handle) will almost certainly be wrong. Candidate: remove from v2 or reserve explicitly under a different, extensible shape. Last-chance point: removing an import is a breaking change.

### 4.7 `stack_save`, `stack_restore` (asyncify setjmp/longjmp)

* **Purpose:** `setjmp`/`longjmp` for the asyncify configuration where wasm EH is unavailable.
* **Signature:** `stack_save(snapshot: stack-snapshot-ptr, val: s32-ptr) -> slong`; `stack_restore(snapshot: const-stack-snapshot-ptr, val: s32)` noreturn. `stack-snapshot` = 3×`u64` (24 B, align 8): slot, generation, level (`fork.rs` encodes `slot`, `generation`, `level` as LE u64).
* **As implemented (`exec/src/fork.rs:205-260`, `asyncify.rs:1522`):** `stack_save` unwinds and on rewind writes the id to `snapshot` and returns 0, or on restore writes `val` and returns 1; `stack_restore` reads the snapshot and raises a `Restore` error through host frames; invalid/stale snapshot ⇒ `RuntimeError` (trap). Only for `asyncify::instrumented(module)`; other modules keep the generated import ⇒ kernel `ENOSYS` (stack_restore: trap).
* **Callers:** `guest/libc/src/setjmp/wasm32/{setjmp,longjmp}.c` in the asyncify sysroot; v1 `stack_checkpoint/stack_restore` share `asyncify.rs`.
* **Smells:** (a) positive non-errno return 1; (b) `snapshot` is a *guest-resident handle with host generation* — a copied `jmp_buf` kept aside while the same frame re-saves at the same depth "cannot be told apart" (documented as unsupported); (c) unrelated guest memory errors become traps; (d) no `-EFAULT` path; (e) naming overlap with v1 (`stack_checkpoint`) and with `checkpoint`; (f) valid only on the thread/level that saved; cross-thread restore undefined (levels are per instance); (g) 1 MiB unwind buffer per instance ("A deeper stack than the buffer holds traps"), no import to size/query.

### 4.8 `context_create`, `context_switch`, `context_destroy`

* **Purpose:** v1 coroutine contexts (greenlet, `makecontext`/`swapcontext`).
* **Signature:** `context_create(entry: u32, id: u64-ptr)`, `context_switch(id: u64)`, `context_destroy(id: u64)`; ids are `u64`, main context id 0.
* **As implemented (`exec/src/function.rs:128-176`, `contexts.rs`):** `EOPNOTSUPP` unless the sys engine and `contexts_supported`; `context_create` requires `entry` to be `fn()->()` (`get_typed_function::<(),()>`; `EINVAL` else), id reserved then written to user memory; `context_switch` runs under task state `Running` (`lib.rs:975`); `context_destroy` of current/main fails (`EINVAL`). Group is per-task and owned by one OS thread (`Shared::owner`).
* **Callers:** compat-libc `wasix_context.c`; libc `makecontext`/`swapcontext`; greenlet.
* **Smells:** (a) engine-dependent availability (not in browser/JS) with `EOPNOTSUPP`; (b) `u64` id vs 32-bit world elsewhere (OK, but the only `u64` extension param besides `snapshot`); (c) hazards not checked in this baseline: contexts across `fork` (asyncify) / `vfork` task switch / signal delivery on a non-main context / `exit` from a sibling context (`ExecError`/`GuestExit` outcomes in `instantiation.rs:1556-1618` tests suggest handled), `shadow stack ownership is the guest's` (guest must allocate stacks; the host does not know them — `sigaltstack`/signal frames write below the *current* `__stack_pointer`); (d) "carried over from wasixv1" semantics (entry-return = exit code 129 in v1 tests) may differ in v2.

### 4.9 `dl_open`, `dl_sym`, `dl_close`, `dl_next_init` (dylink loader ABI)

* **Purpose:** the host side of `dlopen`/`dlsym`/`dlclose`: host loads/instantiates side modules in *every* thread's instance; libc runs constructors itself by draining `dl_next_init`.
* **Signatures:** E16-E19. Handles are `u32` (`@newtype`, C `void*`); `RTLD_DEFAULT=0`, `RTLD_NEXT=0xffffffff`; flags `rtld-{local 0, lazy 1, now 2, noload 4, global 0x100, nodelete 0x1000}`; error text via caller buffer.
* **As implemented (`dylink/src/runtime/{mod.rs,load.rs,policy.rs}`):** `dl_open`: `ESTALE` if the image's loader is retired; **`caller_addr != 0` ⇒ `EOPNOTSUPP` + message**; unknown flag bits or neither NOW/LAZY ⇒ `EOPNOTSUPP`; `file` NULL = main (empty name), max 4096; `search-path` max 65536; candidates through `NativePolicy::paths` (literal paths, **no `$ORIGIN`/`$` expansion**, `runtime path` of needing module then search path); load failures ⇒ `ENOEXEC` + message; concurrent load ⇒ `RestartNoIntr` after servicing; all-store transaction, rollback on failure. `dl_sym`: `ESTALE`/`ENOSYS` guards, `caller_addr != 0` ⇒ `EOPNOTSUPP`; handle 0 (`RTLD_DEFAULT`) ⇒ `EINVAL` (native policy: `resident_handles=false`); invalid handle ⇒ `EINVAL` + "invalid library handle"; missing symbol ⇒ `ENOENT` + message; handle numbering = library index+1. `dl_close`: refcount decrement, `EINVAL` when 0/unknown; never unloads. `dl_next_init`: pops FIFO of queued constructor table indices; writes `0` when module has no `__wasm_call_ctors`; returns 1/0; on fault re-queues and `EFAULT`. Non-dynamic module: `dl_open/sym/close` `ENOSYS`.
* **Callers:** `guest/libc/src/ldso/wasm32/{dlopen,__dlsym,dlclose}.c` (always `caller_addr=0`; `RTLD_NEXT` rejected in libc with "requires caller provenance"; `dlopen` requires NOW or LAZY; `search_path` = `LD_LIBRARY_PATH:/lib:/usr/local/lib:/usr/lib` captured at startup; 1024-byte `dlerror` buffer; startup constructors drained via `__wasixv2_dl_startup`); v1 adapter `calls/dynamic.rs` (own convention, `host_constructors`).
* **Smells:** (a) **`caller-addr` dead parameter** (documented as selecting runtime path/`RTLD_NEXT` base, implemented as "must be 0") ⇒ either implement or drop before freeze; (b) **documented RTLD_DEFAULT/RTLD_NEXT lookups unsupported** though ext.wit says supported; (c) error-channel convention differs from every other import: `-errno` **plus** NUL-terminated message in a caller buffer (`err`,`err-len`, no `-ERANGE`/truncation signal; `dl_close`/`dl_next_init` have no buffer); (d) errno vocabulary for load problems is ad hoc (`ENOEXEC`, `ESTALE`, `EOPNOTSUPP`, `ENOENT`, `ENOSYS`, `EINVAL`, `EFAULT`, `RestartNoIntr`, `EINTR`); (e) hard-coded undocumented size limits (4096/65536); (f) `dl-handle` is `u32` documented as C `void*` — wasm64 width mismatch; handle value `1`=main, 0 invalid for `dl_close`; (g) `dl_next_init` return mixes count/errno; sequencing contract is "libc calls until empty after every dlopen, and before main"; correctness relies on libc's loader lock and a host loader *gate* (`RestartNoIntr`, parked threads) — fork/exec/signal interactions are subtle (loader rounds recently fixed: commits `8c89977`, `75823e6`, `d98204a`); (h) asyncify modules cannot be dynamically linked; (i) no way for the guest to discover dynamic-linking support other than `dl_open` returning `ENOSYS`; (j) ABI of the *loaded modules* (dylink.0, `__wasm_init_tls`, `__tls_size`, `__tls_align`, GOT, table base 3) is a second, wasm-ld-defined ABI the WIT does not capture; (k) `RTLD_NODELETE`, `RTLD_NOLOAD` semantic fidelity; `dlclose` never unloads (documented).

### 4.10 Custom *behaviours* hidden in Linux-named imports (for completeness)

These are not extensions but are where the ABI deviates from "syscall = Linux" and thus need the same scrutiny:

* `clone`/`clone3`: vfork returning 0 then host re-entering through `wasixv2_vfork_return(pid)`; fork via asyncify replacement import (`fork.rs`), **the wasm import's behaviour changes with the module's asyncify instrumentation**; `newsp != 0` ⇒ `EINVAL`.
* `execve`/`execveat`: new image starts in a new instance; vfork parent resumption (`vfork_resume`).
* `exit`/`exit_group`: a vfork child's exit resumes the parent through the same export.
* `futex*`: libc uses `SYS_futex`; raw wasm atomics bypass the kernel (compat).

## 5. General conventions

### 5.1 Errno / result convention

* Every import returns one wasm `i32` result ("Linux `long`"): value, or `-errno` (asm-generic numbering, `@abi-error` enum `errno`). libc treats `(unsigned long)r > -4096UL` as an error (`syscall_ret`, also compat-libc `wasix_compat_result`); consequently values in the last 4095 of the 32-bit range are never valid positive results.
* `@noreturn` imports (`exit`, `exit_group`, `rt_sigreturn`, `stack_restore`) have no result; the shim traps if the host would return.
* Exceptions to "value or -errno": `startup_size` returns a raw `u32`; `dl_next_init`, `stack_save`, `checkpoint` return non-error positives (`1`); `lseek` returns an `i64` (the only import with a 64-bit wasm result; `-errno` as a negative i64).
* Host-internal restart kinds (`Restart`, `RestartNoIntr`, `RestartNoHand`, `RestartBlock`) never reach the guest; the shim loop (`return_to_guest`) reruns or maps to `EINTR`. `RestartNoIntr` is *also* used by the loader/closure paths to park a caller while a dlopen round completes.
* Errors the engine cannot express become **wasm traps/faults** (stale `stack_restore`, wrong `_start` return, bad snapshot memory, unknown handler signature).
* Errno vocabulary for "this host/module cannot do X": `ENOSYS` (kernel lacks capability or ABI instance missing), `EOPNOTSUPP` (engine/ABI instance refuses; closures, contexts, v128-on-JS, dl modes), `ESTALE` (loader retired), `ENOEXEC` (bad library). No single rule.

### 5.2 Pointers, integers, wasm64

* wasm32/ILP32 only; "wasm64" is explicitly out of scope (compatibility.md "Not supported": v1 wasm64; kernel address spaces 32-bit). `types.wit` marks 5 aliases `@pointer-sized` (`uptr`, `ulong`, `slong`, `usize`, `ssize`) as the future widening points, with WIT declaring the wasm32 width.
* Extension fields that are *not* pointer-sized yet carry pointers/handles or are width-sensitive: `dl-handle` (`u32`, C `void *`), `callback`/`entry`/`backing`/`closure`/`function` (`u32` table indices; tables stay 32-bit under memory64 so this is plausible but unstated), `stack-snapshot` (3×u64), `reflection-result` (`u16`s), `context` ids (`u64`), `start_block` offsets, `ucontext` slots (`ulong`), `startup` block words (`ulong`).
* 64-bit quantities are passed as one `i64` param (`@merged-i64`; `pos`, `offset`, `len`); no register pairs.
* Memory limit: instance memory ≤ 4 GiB (`Abi::memory_limit = 1<<32`); `mmap` offset is a byte `i64`.

### 5.3 Struct layout and strings

* Records: riscv32 layout == wasm32 layout, every record has `@size`/`@align`, generator computes and asserts them; libc side asserts against musl headers for syscalls records (`wasixv2_asserts.c`). Extension records: `reflection-result` (6/2, asserted in compat-libc `wasix_function.c`), `stack-snapshot` (24/8, no libc-side assert found), `ucontext` (prose only, constants duplicated in `exec/src/signal.rs` and libc).
* Strings: NUL-terminated `cstr` (`uptr`) for paths/symbols; lengths for buffers (`buf` + `usize`); error text returned in caller buffers (`dl_*`). `argv/envp`: arrays of 32-bit pointers. Max sizes enforced by host but undocumented in WIT for `dl_*` (4096/65536).
* All user memory is passed as references (`UserPtr/UserSlice/UserCStr`) and copied on demand by the kernel, preserving Linux error precedence (`EBADF` before `EFAULT`).

### 5.4 File descriptors and handles

* fds: `fd = s32` (`@newtype`, plain `int` in C). Opaque host handles in extensions are small integers with their own namespaces: `dl-handle` (library index+1), closure/function indices (table slots), `context` ids (`u64`), `stack-snapshot` (slot/generation/level), thread ids (`tid` as the caller's pid-namespace sees it).
* No handle for "the process/ABI" itself; no generic `ioctl`-like escape for extensions (adding capability = adding an import).

### 5.5 Feature negotiation / versioning

* Link-time only: an import the host does not define leaves the module unlinkable ("An import no syscall answers to stays undefined, and the module fails to link", `generated.rs:44`). Unimplemented but declared imports return `ENOSYS`. Policy: "No optional imports"/"minimum-kernel policy"/"No version suffixes" (abi-and-codegen.md).
* ABI selection: `Wasixv2::matches` = imports anything from module `wasixv2`; dylink composes if the module has a `dylink.0` section; wasix1 adapter selected by its own import modules. No ABI-version custom section, no `getauxval`-style capability word (`AT_HWCAP` = 0), no `uname`-style ABI version beyond the fixed `7.2.0-wasixv2` string; WIT package version `0.1.0` is not exported.
* Extension availability is *capability-dependent* (asyncify instrumentation, dynamic linking, sys engine vs browser/JS, embedder flag for checkpoint, `contexts_supported`). The only discovery mechanism is calling the import and interpreting `ENOSYS`/`EOPNOTSUPP`/`EINVAL`.
* After the freeze only additive changes are possible ("Never change an existing import's signature"); the generator rejects name collisions; unknown WIT annotations are errors; kernel traits are not stable (not published), but "name + signature stable for guests".
* Guest-export names (`wasixv2_thread_start`, `wasixv2_vfork_return`) and the guest-memory formats (`ucontext`, `start_block`, startup block) are **not versioned at all** and cannot be changed additively without a new import (host must know which entry/layout the guest speaks).

### 5.6 Threading, fork, exec, snapshot hazards (cross-cutting)

* Every thread is its own wasm instance; dynamic linking, closures and the table must be replicated into every store (all-store transaction parks other threads via task work).
* `clone` fork unwinds the whole stack (asyncify only, outermost level only); `thread_spawn` + fork: child has only the forking thread.
* vfork: parent instance runs as child on shared memory; `execve`/`exit` re-enter parent via `wasixv2_vfork_return` (stack of 16 vfork points per thread in libc: `vfork.c MAX_DEPTH`; deeper ⇒ `EAGAIN` from libc).
* Signal delivery on top of the interrupted wasm stack; fork from a signal handler is `ENOSYS`; handlers may rewrite `__stack_pointer`/`__tls_base` restore slots.
* Checkpoint/restore, record/replay: not implemented; the ABI has one placeholder (`checkpoint`) and no journaling hooks; guest-memory-resident host handles (`stack-snapshot`, `ucontext` slots, closure descriptor arrays in host-owned memory, `start_block`) would all need serialization semantics if checkpoint is ever implemented.

## 6. Open questions the baseline could not settle

1. The earlier "mostly clean" Linux validation is not in the repo; the deleted pre-`c2eddfd` docs (`docs/RISCV.md`, `PREEMPTION.md`, `ARCHITECTURE.md`) might contain intent but their blobs were not retrievable offline.
2. Whether `thread_spawn` rejects `CLONE_PIDFD|CLONE_PARENT_SETTID`, and exact `context_*` error codes across `fork`/`vfork`/signals, were not tested.
3. Behaviour of `dl_next_init` on a non-dynamic wasixv2 module (returns 0 by commit `d74448b`/`144f1d7`, not re-verified here).
4. No wasm64 design exists to compare the extension layouts against.
