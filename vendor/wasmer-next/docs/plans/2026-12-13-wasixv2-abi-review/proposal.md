# WASIX v2 ABI: pre-freeze review and change proposal (2026-12-13)

Status: draft for decision. Authors: lead reviewer (Claude), second reviewer (Astra).
Checkout: wasmer-next `origin/main` `9bfdc04`; paths relative to the repo root.
Inputs: `baseline.md` (verified; corrections in §1.5), owner decisions (§0.2).

<!-- LEAD:BEGIN summary -->
## 0. Summary

### 0.1 Key changes (must land before the freeze unless marked)

Class: **A** = signature or semantic change, must land before the freeze; **B** = contract or doc fix, lands now but is not wire-breaking; **C** = additive, can come later (listed so nothing frozen blocks it).

| # | Item | Change | Class |
|---|------|--------|-------|
| K1 | `thread_spawn` | Becomes a clone3 superset: `thread_spawn(args: *const clone_args, args_size, start: *const thread_start, start_size)`. 64-bit flags, separate pidfd, `exit_signal`; the host sets `__stack_pointer` from `stack`/`stack_size` | A |
| K2 | `CLONE_SETTLS` / `start_block` | `tls` *is* the child's `__tls_base` on every path (fork, thread, shared-VM process). The host stops reading libc's `start_block` at offset 20; `start-arg` becomes truly opaque | A |
| K3 | Guest exports and memory contracts | `wasixv2_thread_start`, `wasixv2_vfork_return`, `_start`, the required globals/tables, the signal frame and the startup block become specified in WIT (a `world` plus records) and are validated at bind time; libc's ext header is generated | A (frame/start records), B (rest) |
| K4 | `startup_size`, `startup_get` | `startup_size() -> u32` and `startup_get(..) -> s32` both become `-> slong` | A |
| K5 | `signal_callback_register` | Gains `flags: u32` (must be 0); the trampoline is validated at registration; one table-selection rule | A |
| K6 | `call_dynamic` | flags=0 means strict; `CALL_DYNAMIC_LAX` = 0x2 with a precise prefix rule; the old `STRICT` value 0x1 is retired (EINVAL, never reused); the false "types must match" promise is removed | A |
| K7 | `reflect_signature` | Kept and redesigned (table-index, u32 counts, flags word with CACHEABLE, caller-sized output, host-derived cacheability, sealed table); wasix-org CPython's trampoline depends on it; **owner decision Q6: keep, redesigned** | A |
| K8 | `checkpoint` | Removed (owner decision) | A |
| K9 | Errno rule | ENOSYS = not implemented by this host; EOPNOTSUPP = implemented but unavailable for this image/engine/context; the affected imports change codes | A |
| K10 | Handle release | Unknown or already-released handle = EINVAL for `closure_free`, `context_destroy`, `dl_close` (`context_destroy` is idempotent today) | A |
| K11 | `dl_*` | `dl_next_init` output becomes a table-index pointer; `caller_addr` gets defined semantics; RTLD_DEFAULT is implemented; limits documented; ENOSYS → EOPNOTSUPP for non-dynamic images | A/B |
| K12 | `stack_save/restore`, `context_*`, `closure_*` | Kept (needed by setjmp in the asyncify sysroot, greenlet and libffi); contracts tightened (same-instance rule, use-after-free = UB, entry return = fault) | B |
| K13 | Feature discovery | `AT_HWCAP` (wasm engine features) and `AT_HWCAP2` (WASIX extension eligibility for this image) bits, `AT_MINSIGSTKSZ` | C (bit assignments reserved now) |
| K14 | ABI descriptor | Custom section `wasixv2.abi` {size, version, required, optional}; absent = baseline. Host parsing and rejection are part of the frozen baseline; emission by libc can follow | A (host parsing), C (emission) |
| K15 | wasm64 | Second namespace `wasixv2_64` (riscv64-shaped, LP64, table64), its own WIT and libc target `wasm64-wasixv2`; specified and reserved, **draft until implemented** (owner decision) | spec now, frozen later |

### 0.2 Decisions log (owner, Q1–Q8)

* Q1 wasm64: two namespaces, each with its own WIT; the 64 variant designed on its own merits; libc split too. Q7: the 64 namespace stays a draft (reserved, specified, not frozen) until implemented.
* Q2: remove `checkpoint`. Q3: `call_dynamic` strict by default plus an explicit LAX flag. Q5: `thread_spawn` as a clone3 superset.
* Q4: keep only what Python FFI (ctypes/cffi/libffi) and greenlet need; drop what v2 makes redundant; reasons per import in §4.
* Q6 `reflect_signature`: **keep, redesigned** as proposed (origin: PR wasmerio/wasmer#5653; consumer: wasix-org CPython `Python/wasix_trampoline.c`).
* Q8 asyncify build: **keep `stack_save`/`stack_restore` in the frozen v2 ABI**; host support is optional and discoverable (`EOPNOTSUPP` plus the `AT_HWCAP2` asyncify bits); retiring the asyncify sysroot is a separate, later decision.
<!-- LEAD:END summary -->

## 1. Analysis of the current ABI

<!-- LEAD:BEGIN analysis -->
### 1.1 Structure

* One import module `wasixv2`: 315 Linux syscalls (`lib/wasix/codegen/wit/syscalls.wit`, riscv32 names and numbers) and 19 extensions (`lib/wasix/codegen/wit/ext.wit`), all typed core-wasm imports returning one `i32` ("Linux `long`": value or `-errno`), except `lseek` (`i64`) and the `@noreturn` imports.
* Generated from the WIT: Rust types (`wlk/crates/abi/src/generated.rs`), the `Syscalls` trait (`wlk/crates/syscalls/src/generated.rs`, every method defaults to `ENOSYS`), wasm shims (`lib/wasix/exec/src/generated.rs`), and libc's syscall headers and layout asserts. **Not generated:** the extension declarations libc uses (`guest/libc/arch/wasm32/wasixv2_ext.h`, hand-written; header comment, lines 7-8).
* Out-of-WIT contracts the host depends on: guest exports `_start`, `wasixv2_thread_start(i32,i32)` (`lib/wasix/exec/src/thread.rs:196`), `wasixv2_vfork_return(i32)` (`lib/wasix/exec/src/process.rs:1443`); globals `__stack_pointer`, `__tls_base`; tables `__indirect_function_table` / `__wasix_exec_table`; asyncify exports; libc's `struct start_block` (`guest/libc/src/thread/wasm32/clone.c:41-53`, read by the host at offset 20, `lib/wasix/dylink/src/runtime/policy.rs:209-218`); the signal frame (prose in `ext.wit:60-99`, constants duplicated in `lib/wasix/exec/src/signal.rs:11-28` and `wasixv2_ext.h:52-62`); the startup block (prose, `ext.wit:14-29`).
* A second ABI layer for dynamically linked images (`lib/wasix/dylink`) implements `dl_*` and `closure_*`; non-dynamic images get errors from defaults in `lib/wasix/exec/src/abi.rs:189-330`.

### 1.2 Conventions in force

* Value-or-`-errno` returns; libc treats `(unsigned long)r > -4096UL` as an error. Flags stay raw bits; the kernel validates them as Linux does (`docs/architecture/abi-and-codegen.md` "The syscall trait").
* Typed imports, no optional imports, minimum-kernel policy, no version suffixes: "name plus signature is stable" (`abi-and-codegen.md:58-87`).
* riscv32 as the reference but in 64-bit shape: time64 only, 64-bit `off_t`, `lseek`/`mmap` widened (`abi-and-codegen.md:41-48`). That shape keeps the 64-bit namespace's *syscall semantics* close (§3), though layouts, table64 and the host memory model are full work.

### 1.3 Strengths (keep)

* The Linux-mirroring table is clean: riscv32 layouts are asserted on both sides (`@size/@align`, `wasixv2_asserts.c`), errno, signal and flag values are asm-generic, and user memory is passed by reference so Linux error precedence holds. Our quick pass (§5) found no signature defect in it.
* The extension set is small, and almost every extension already returns `slong` (exceptions: `startup_size` `u32`, `startup_get` `s32`, and the `@noreturn` `stack_restore`).
* Restart handling stays inside the host (restart kinds never reach the guest).

### 1.4 Systemic problems

1. **Hidden ABI.** The most change-resistant parts (guest exports, the start block, the signal frame, the startup block) are prose or hard-coded constants with no generator, no libc-side check and no version. They cannot evolve additively: the host has no way to learn which layout a guest speaks. Worst case: `thread_spawn` documents `start-arg` as guest-defined, yet the dylink layer reads libc's private field at offset 20.
2. **Inconsistent meaning of `tls` (`CLONE_SETTLS`).** The asyncify fork path writes `tls` into the `__tls_base` global (`lib/wasix/exec/src/fork.rs:165-174`); for threads, libc passes its `struct pthread` pointer and derives `__tls_base` itself (`clone.c:63,125`, `guest/libc/src/env/wasm32/__init_tls.c:73-83`). The same argument means two different things.
3. **Capability depends on invisible module properties** (asyncify instrumentation, dynamic linking, sys engine), discoverable only by calling and getting ENOSYS or EOPNOTSUPP, and with no rule for which of the two.
4. **Overlapping thread creation** (`clone`, `clone3`, `thread_spawn`) with different flag widths and subsets; `thread_spawn` cannot express clone3-only features.
5. **Contracts that promise more than the implementation can deliver:** `call_dynamic` "types must match" (it only sees bytes), `closure_free` "calling it afterwards traps" (slots are reused), `dl_sym` "RTLD_DEFAULT supported" (EINVAL today), the `caller-addr` semantics (non-zero rejected).
6. **Dead weight:** `checkpoint` (never implemented, no caller). (`reflect_signature` looked dead in-tree, but its consumer is the out-of-tree CPython port; see its section.)
7. **wasm32 baked into extension layouts** (u32 words in prose layouts, `uptr-ptr` for a table index), while the owner commits to wasm64 (§3).

### 1.5 Corrections to the baseline

* `startup_get`'s 16-byte alignment requirement *is* documented (`ext.wit:14`); only the C header says so too (`wasixv2_ext.h:17-18`).
* The 0/1 success returns of `stack_save` and `dl_next_init` are not errno violations: they are values in the value-or-`-errno` convention (setjmp-like and iterator-like). Kept.
* `dl_next_init` on a non-dynamic image returns 0 (empty queue), as verified at `lib/wasix/exec/src/abi.rs:324-333`.
* `thread_spawn` rejects `CLONE_PIDFD|CLONE_PARENT_SETTID` aliasing in the process path (`wlk/crates/kernel/src/process.rs:1289-1294`); the thread path requires `CLONE_FS|CLONE_FILES` beyond Linux's prerequisites and excludes `CLONE_PIDFD` (`wlk/crates/kernel/src/thread.rs:205-227`).
* Context safety is partly guarded already: process creation only from context 0 (`lib/wasix/exec/src/lib.rs:317-329`, kernel `process.rs:1284-1287` EOPNOTSUPP), and no context operations on a borrowed vfork instance (`lib/wasix/exec/src/contexts.rs:203-206`).
* The signal path uses only `__indirect_function_table` (`signal.rs:43`), while the function-table path prefers `__wasix_exec_table` (`lib/wasix/exec/src/function.rs:20-31`): two selection rules.
<!-- LEAD:END analysis -->

## 2. Cross-cutting decisions

<!-- LEAD:BEGIN cross-cutting -->
### D1 Result convention (A)

* Every *extension* that can fail returns `slong` (pointer-sized; `i32` in `wasixv2`, `i64` in `wasixv2_64`). Success is any bit pattern outside `[-4095, -1]` (pointer results such as `mmap`/`brk` above 2 GiB are valid on wasm32); `-errno` is in `[-4095, -1]`. Size and count results are additionally bounded by the signed maximum (a larger size is refused with `-E2BIG`/`-EOVERFLOW`). Offenders today: `startup_size` (`u32`) and `startup_get` (`s32`) (K4). `lseek` stays the Linux-justified `i64` exception on wasm32.
* Non-error values with meaning (0/1 of `stack_save`, the "took one / queue empty" of `dl_next_init`) are fine and stay.
* `@noreturn` imports have no result. A misuse the host cannot report (for example a stale `stack_restore`) is a fault, as on Linux a corrupt `jmp_buf` crashes. Faults are documented per import, never silent.
* Outputs on error (extensions only; Linux imports keep Linux's partial-write and EFAULT behaviour): an extension writes guest outputs only on success, unless its doc names a partial-output case (`read`-style counts, `EOVERFLOW` size reporting). A call that already ran guest code (`call_dynamic`) may fail with `EFAULT` writing results after the callee ran; documented, not atomic.

### D2 Errno vocabulary for "cannot" (A)

| errno | Meaning | Changes |
|---|---|---|
| `ENOSYS` | This host does not implement the operation at all (the default of the generated trait). | — |
| `EOPNOTSUPP` | Implemented, but unavailable for this image, engine or context (not asyncify-instrumented, not dynamically linked, no stack switching in this engine, borrowed vfork instance, non-zero context id at fork). | `stack_save` on a non-asyncify module (today ENOSYS, `ext.wit:187`); `dl_open/sym/close` on a non-dynamic image (today ENOSYS, `exec/src/abi.rs:254,294,309,319`); the kernel's "no capability supplied" (`wlk/crates/kernel/src/lib.rs:1137-1146` and its siblings) stays ENOSYS |
| `EINVAL` | Malformed request: unknown flag bits, a bad handle, a size that is too small for a sized struct, unknown non-zero reserved fields. Unknown bits are always rejected in new custom requests (closed-world input). | — |
| `EFAULT` | Guest memory unreadable or unwritable. Never a trap where the import has a result (`@noreturn` imports, which have none, fault). | `stack_save` writing the snapshot (today a trap, `exec/src/fork.rs:250-256`) |
| `ESTALE` | A handle or epoch invalidated by exec or a retired loader. | — |
| `ENAMETOOLONG` | A string over a documented limit. | `dl_open`/`dl_sym` (today EFAULT from `read_cstr`, `lib/wasix/dylink/src/runtime/load.rs:272-276`) |

### D3 Feature discovery (C, bit layout reserved now)

* Primary mechanism: the auxiliary vector, as on Linux. `AT_HWCAP` = wasm engine features usable by this instance (bit 0 threads/shared memory, 1 exception handling (exnref), 2 simd128, 3 relaxed-simd, 4 tail calls, 5 memory64, 6 stack switching; more appended). `AT_HWCAP2` = WASIX extension *eligibility for this image*: bit 0 dynamic linking (`dl_*`), 1 closures, 2 `call_dynamic` with v128, 3 coroutine contexts, 4 asyncify fork, 5 asyncify setjmp (`stack_*`). Today `AT_HWCAP` is 0 (`wlk/crates/kernel/src/startup.rs:18`), contradicting `abi-and-codegen.md:51-52`.
* Bits are conservative per-image eligibility, not a per-context guarantee: an operation can still return `EOPNOTSUPP` in a context that forbids it (fork from a non-main context, contexts on a borrowed vfork instance, fork from a signal handler). An old host emits 0, which is the correct "absent" answer, so the mechanism is additive.
* `AT_MINSIGSTKSZ` (Linux's mechanism for frame size): the host's frame + red zone + alignment needs, not handler usage. libc's `sysconf(_SC_MINSIGSTKSZ)`/`MINSIGSTKSZ` follow it.
* No mandatory query import now. If per-context queries are ever needed, add a `riscv_hwprobe`-shaped key/value import later (additive).

### D4 ABI descriptor and evolution of memory contracts (A host parsing, C emission)

* Custom section `wasixv2.abi` (`wasixv2_64.abi` for the 64 namespace), the analogue of an ELF ABI note: `{u32 size; u32 version; u64 required; u64 optional}` little-endian. Absent = version 1 with no flags = the *final frozen baseline* defined by this proposal (not the pre-review layouts). Version 1 defines no `required` or `optional` bits; writers emit reserved bits as zero, and readers ignore unknown `optional` bits. A host refuses a module with an unknown `required` bit and ignores unknown `optional` bits. libc emits it from crt (`__attribute__((section(".custom_section.wasixv2.abi")))`).
* That's the only way to change a guest-memory or guest-export contract (frame, start, startup block) after the freeze without a replacement import: the module declares which version it speaks. Per-call opt-ins use the `flags` arguments added in K5/K1.
* **Host parsing is part of the freeze baseline (A):** a host that ignored the section could misread a future module's contracts, so every frozen-baseline host must parse it and reject: an unknown `version`, any unknown `required` bit, a section shorter than 24 bytes or than its own `size`, or more than one such section. `size` larger than known with a zero tail is accepted (D5). Emission by libc is additive, but should start with the first release.

### D5 Struct and reserved-field rules (A for new records)

* Linux structs stay exactly Linux (no WASIX tails on Linux-owned structs: Linux owns `clone_args`, `open_how`, `statx` growth).
* New WASIX request records are size-versioned, clone3 style: the caller passes `size`; the host accepts any `size` ≥ the first version, requires bytes it doesn't know to be zero (`E2BIG` like clone3, otherwise), and treats missing tail fields as zero.
* New WASIX output records get a caller-supplied size: the host writes `min(size, known)` bytes and returns or reports the full size where useful.
* Every custom memory layout (signal frame, startup block, start record, snapshot) is a WIT record with `@size/@align` per namespace, generated into Rust and C and asserted on both sides. Prose layouts are not allowed.
* Free/destroy operations stay fixed-shape (no blanket flags); creation/request operations get flags or a size.

### D6 Integer and index typing (A)

* Addresses and sizes use the pointer-sized aliases. Table indices get a dedicated alias `table-index` (u32 in `wasixv2`; u64 in `wasixv2_64`, because LLVM's wasm64 target uses a 64-bit table and passes `i64` to `call_indirect`; host values must fit the actual table). Opaque host handles (`dl-handle`, context ids, fds) are fixed-width in both namespaces (`u32`, `u64`, `s32`). Fixed-width scalars (pid, signo, flags, counts) stay fixed-width in both namespaces: no blanket widening.
* Fixes in `wasixv2`: `dl_next_init` `ctors: uptr-ptr` becomes `table-index-ptr`; `signal_callback_register(callback)`, `call_dynamic(function)`, `closure_*` and `context_create(entry)` use `table-index`. Wire width unchanged on wasm32 (no binary change), but the WIT states it.

### D7 Out-of-WIT contracts become WIT (A for records, B for the rest)

* A WIT `world wasixv2-program` per namespace lists the imports and an exported interface `guest` with `wasixv2-thread-start: func(tid: s32, arg: uptr)` and `wasixv2-vfork-return: func(child: pid)`, plus `_start`. The generator emits host validation and C prototypes. Validation is conditional on use: `_start` is required for a process; `wasixv2_thread_start` is checked when a thread is first spawned and `wasixv2_vfork_return` when a vfork is requested, *before* any side effect (the spawn or vfork fails with `EOPNOTSUPP`, instead of faulting later); exact core types are checked whenever present. Globals and tables WIT cannot express are listed in a `@required-exports` annotation: `__stack_pointer` (mut, pointer type), `__tls_base` (mut, pointer type, required for threads), `__indirect_function_table` (the one table both the signal and function-table paths use; `__wasix_exec_table` and `__wasix_exec_table_stable` leave v2 and stay v1-internal).
* Core-wasm raw lowering, not the component model: the generator needs explicit raw-ABI annotations for exports, as it has for imports (`lib/wasix/codegen/wit/README.md`).
* `guest/libc/arch/wasm32/wasixv2_ext.h` becomes generated (as `wasixv2_syscalls.h` already is), with a drift test next to `cargo test -p wasix-codegen --test guest_libc`.

### D8 Handle release (A)

* `closure_free`, `context_destroy` and `dl_close` of an unknown or already-released handle return `EINVAL` (like `close` gives `EBADF`). For `dl_close` "released" means the handle has no outstanding reference from `dl_open`: n successful opens allow n closes, and residency of the code is irrelevant. The v1 adapter keeps v1's idempotent behaviour by mapping (it already does so for closures).
<!-- LEAD:END cross-cutting -->

## 3. Two namespaces: `wasixv2` (wasm32) and `wasixv2_64` (wasm64)

<!-- LEAD:BEGIN wasm64-policy -->
Owner decision (Q1, Q7): two variants, each in its own import namespace and its own WIT, with the 64 variant designed on its own merits. The 64 namespace is **specified and reserved but stays a draft** until a host and libc implement it; only `wasixv2` freezes now.

| | `wasixv2` | `wasixv2_64` |
|---|---|---|
| Import module | `wasixv2` | `wasixv2_64` |
| Guest target | `wasm32-wasixv2` (memory32, ILP32) | `wasm64-wasixv2` (memory64, LP64, table64) |
| Linux reference | riscv32 table, 64-bit-shaped (time64, `off_t` 64) | riscv64 / asm-generic 64-bit table: Linux's 64-bit names and numbers (`clock_gettime` 113, `fcntl`, `newfstatat`, `lseek`, `mmap`, `statfs`, `sendfile`, `ppoll`, ...); no `*_time64` (table in §3.1) |
| WIT | `lib/wasix/codegen/wit/` (as today) | `lib/wasix/codegen/wit64/`: own `syscalls.wit`, `ext.wit`, `types.wit`. May `use` shared fixed-width packages (errno, signal numbers, flag sets, `clone_args`, `statx`), and nothing pointer-dependent is shared |
| Pointer/size aliases | `uptr`/`usize`/`ulong`/`slong` = 32 bit | 64 bit |
| `table-index` | u32 | u64 (LLVM wasm64 passes `i64` to `call_indirect`, `llvm/test/CodeGen/WebAssembly/call-wasm64.ll`); a toolchain choice WASIX adopts, not a memory64 necessity |
| Fixed-width scalars, handles | pid/fd/signo/flags/counts/`dl-handle`/context id fixed-width, identical in both | same |
| Custom records | per-namespace WIT records with `@size/@align` | own records; fixed-u64 records (`clone_args`, `thread-start`, `stack-snapshot`) are byte-identical |
| ABI descriptor | `wasixv2.abi` | `wasixv2_64.abi` |
| Status | freezes with this review | draft until first implementation |

Design rules for the 64 extensions (sketch; §4 gives both shapes where they differ):

* The same extension set and names, re-specified with pointer-sized addresses/sizes and `table-index` = u64. Callback and export signatures use the natural C types: signal trampoline `(i32 signo, i64 info, i64 uctx) -> ()`, `wasixv2_thread_start(i32 tid, i64 arg)`, `wasixv2_vfork_return(i32 pid)`.
* Signal frame: a riscv64-shaped `ucontext_t` (u64 slots; Astra's anchors in §3.1: `uc_mcontext` at 176, 960 bytes total, 16-aligned), with the same slot semantics as wasm32 (see the `signal_callback_register` section in §4). `siginfo_t` stays 128 bytes with 8-byte alignment.
* Startup block: 8-byte words, same order; auxv as on riscv64.
* "Committed but not implemented" concretely means: (1) the WIT64 files exist in-tree and are reviewed with this proposal's follow-up; (2) codegen generates and golden-tests the 64 bindings (Rust types and layout asserts, C headers, a layout-assert C file checked against musl's riscv64 headers), so the 64 spec cannot rot; (3) the host's ABI selection recognizes `wasixv2_64` and refuses such modules with a clear "not implemented" error (no partial support); (4) the kernel `Syscalls` trait is internal and does not have to become width-generic now; (5) until the draft is lifted, defects may be fixed freely, and the freeze rules of §2 apply from the first release that accepts wasm64 modules.
* Nothing in the frozen 32 design may assume the 64 one shares its imports or layouts. The only shared commitments are names and semantics of extensions, errno values, flag values and fixed-width records.
<!-- LEAD:END wasm64-policy -->

### 3.1 `wasixv2_64` syscall table and LP64 layouts

<!-- ASTRA:BEGIN wasm64-table -->
**Status:** specify and reserve a distinct LP64 ABI now, but keep it a draft until implemented and validated (owner decision Q7). It is not frozen with wasm32. This is a separate import module and WIT, not an instruction to mechanically widen the wasm32 WIT.

Use `wasixv2` for wasm32/ILP32 and `wasixv2_64` for wasm64/LP64. The latter follows the riscv64/asm-generic table, excluding RISC-V hardware operations that have no wasm meaning. The in-tree comparison below uses `lib/wasix/codegen/wit/syscalls.wit` (315 declarations) and `guest/libc/arch/riscv64/bits/syscall.h.in`; validate the final list against one pinned Linux revision. Modern Linux generates architecture tables from [scripts/syscall.tbl](https://raw.githubusercontent.com/torvalds/linux/master/scripts/syscall.tbl), with ABI selectors replacing much of the older __SC_3264/__SC_COMP machinery. A compat implementation symbol is not automatically a distinct guest syscall.

#### Same-number name/signature differences

| Number | wasm32 import | wasm64 import / action |
|---|---|---|
| 25 | fcntl64 | fcntl; pointer/long command argument is LP64 |
| 43 | statfs64(path, size, out) | statfs(path, out); remove size argument |
| 44 | fstatfs64(fd, size, out) | fstatfs(fd, out); remove size argument |
| 45 | truncate64 | truncate; signed 64-bit length |
| 46 | ftruncate64 | ftruncate; signed 64-bit length |
| 62 | lseek | lseek; already uses i64 offset/result on wasm32 |
| 71 | sendfile64 | sendfile; LP64 count and offset-pointer address |
| 79 | absent | newfstatat with LP64 kernel stat |
| 80 | absent | fstat with LP64 kernel stat |
| 84 | sync_file_range | retain name/order; no sync_file_range2 substitution |
| 222 | mmap | retain name and byte offset; LP64 address/length/result |
| 223 | fadvise64_64 | fadvise64 |

Retain pread64/pwrite64/getdents64/prlimit64 names: the suffix alone does not mean “32-bit-only.” Keep merged single-i64 file offsets, including preadv/pwritev and their v2 forms; record this deliberate typed-wasm rule separately from Linux register-pair entry conventions.

#### Time64 namespace replacements

The wasm64 variants below use native 64-bit time structures under Linux's normal names/numbers; do not also import the wasm32 time64 block.

| wasm32 name / nr | wasm64 name / nr |
|---|---|
| clock_gettime64 / 403 | clock_gettime / 113 |
| clock_settime64 / 404 | clock_settime / 112 |
| clock_adjtime64 / 405 | clock_adjtime / 266 |
| clock_getres_time64 / 406 | clock_getres / 114 |
| clock_nanosleep_time64 / 407 | clock_nanosleep / 115 |
| timer_gettime64 / 408 | timer_gettime / 108 |
| timer_settime64 / 409 | timer_settime / 110 |
| timerfd_gettime64 / 410 | timerfd_gettime / 87 |
| timerfd_settime64 / 411 | timerfd_settime / 86 |
| utimensat_time64 / 412 | utimensat / 88 |
| pselect6_time64 / 413 | pselect6 / 72 |
| ppoll_time64 / 414 | ppoll / 73 |
| io_pgetevents_time64 / 416 | io_pgetevents / 292 |
| recvmmsg_time64 / 417 | recvmmsg / 243 |
| mq_timedsend_time64 / 418 | mq_timedsend / 182 |
| mq_timedreceive_time64 / 419 | mq_timedreceive / 183 |
| semtimedop_time64 / 420 | semtimedop / 192 |
| rt_sigtimedwait_time64 / 421 | rt_sigtimedwait / 137 |
| futex_time64 / 422 | futex / 98 |
| sched_rr_get_interval_time64 / 423 | sched_rr_get_interval / 127 |

Number 415 is a hole, not a missing entry. Same-name getitimer/setitimer and getrusage must use LP64 timeval layouts, despite having no time64 suffix.

#### Imports present only in the 64-bit selection

In addition to newfstatat/fstat and the replacements above, include the riscv64 entries absent from the current wasm32 interface: io_getevents(4), nanosleep(101), getrlimit(163), setrlimit(164), gettimeofday(169), settimeofday(170), adjtimex(171), wait4(260). These older calls can be implemented through shared kernel logic; do not invent wasm32 imports merely for symmetry. Keep lookup_dcookie(18), nfsservctl(42), riscv_hwprobe(258), and riscv_flush_icache(259) omitted in both. The arch_specific_syscall constant 244 is a reserved range marker, not an import. Do not add renameat(38) merely because another asm-generic architecture enables that conditional entry.

The local riscv64 libc list stops before rseq_slice_yield(471) and fchroot(472), while the wasm32 WIT includes both. This is **snapshot drift**, not proof they are 32-bit-only. Include common syscalls from the same pinned revision in both namespaces. Likewise memfd_secret(447) is already declared on wasm32; do not accidentally drop it during an architecture-table regeneration without an explicit decision.

#### LP64 records and scalar roles

The numbers here are proposed wire layouts derived from the indicated UAPI/libc definitions; implementation must pin them with generated target-specific assertions. “Kernel” matters: libc's public types can contain extra padding/reserved storage.

| Record | Current wasm32 | LP64 wire layout / action |
|---|---|---|
| iovec | 8 bytes, align 4 | 16/8: base at 0, len at 8 |
| user_msghdr | 28/4 | 56/8: name0, namelen8 (s32), iov16, iovlen24, control32, controllen40, flags48 |
| mmsghdr | 32/4 | 64/8: header0, msg_len56 (u32), trailing padding |
| kernel sigaction | 16/4 | 24/8: handler0, flags8, 8-byte mask16; no sa_restorer |
| sigaltstack | 12/4 | 24/8: sp0, flags8 (s32), size16 |
| kernel rusage | 72/4 | 144/8: two 16-byte timevals plus fourteen signed 64-bit counters; do not include libc's extra reserved array |
| kernel stat | absent from current imports | 128/8 asm-generic LP64 layout, including 32-bit mode/nlink/uid/gid and blksize |
| statx | 256/8 | Retain fixed-width layout; do not widen fields |
| siginfo | 128/4; union begins12 | 128/8; union begins16; pointer, band and clock payload fields change width/offset |
| ucontext / mcontext | 816/16; mcontext160 | If retaining riscv64-shaped libc envelope: ucontext960/16; flags0, link8, stack16, sigmask40, mcontext176; mcontext784/16 = 32 u64 slots + 528-byte FP envelope |

Record evidence: current WIT `types.wit:909,2658,2673,2702,3128,5207`; `guest/libc/arch/riscv64/bits/signal.h:10-72`; `guest/libc/include/sys/socket.h:22-42`; and [kernel signal definitions](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/asm-generic/signal.h), [kernel stat](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/asm-generic/stat.h), [kernel siginfo](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/asm-generic/siginfo.h). Preserve the distinction between the 8-byte kernel signal mask and libc's 128-byte sigset_t. The WASIX mcontext slots describe WASIX execution state; they are not actual RISC-V registers.

Also audit cmsghdr, flock, statfs, robust-list, fd_set, sysinfo, mq_attr, sigevent and SysV IPC records; any pointer/long member needs a separately declared LP64 layout. Keep kernel_timespec, clone_args, open_how and other explicitly fixed-width records fixed where their Linux definitions require it. File descriptors, pid/uid/gid, signal numbers, flags declared u32 and socklen remain 32-bit.

**Table width.** Define the wasm64 selected function table as table64 and table-index as u64. This is an explicit WASIX64/toolchain commitment, not an inference that all memory64 modules inherently require table64. [LLVM's wasm64 indirect-call tests](https://raw.githubusercontent.com/llvm/llvm-project/main/llvm/test/CodeGen/WebAssembly/call-wasm64.ll) use i64 indices directly. Thread entry is (i32,i64)->(); signal trampoline is (i32,i64,i64)->(); closure backing is (i64,i64,i64)->(). Host table APIs, dlsym function results, callbacks, closure slots, and constructor outputs must not truncate to u32. Table *number* remains distinct from table element index.

**Drift/freeze gate.** Generate both syscall inventories from the same pinned Linux source with explicit ABI selector sets and a small reviewed exception manifest. Compare exact imports/signatures/numbers and every record offset/size/alignment against riscv32 and riscv64 clang UAPI dumps, then independently compile wasm32-wasixv2 and wasm64-wasixv2 libc probes against the generated headers. Check representative emitted wasm imports/exports and table widths, not only C sizeof. Reject accidental inclusion of compat aliases, silent new syscall-register arguments, and mixed-width side modules. These checks are a gate for each namespace's own freeze; wasm64 stays draft until its implementation and validation pass.
<!-- ASTRA:END wasm64-table -->

### 3.2 libc for both namespaces

<!-- LEAD:BEGIN libc-split -->
Not implemented now; constraints so the frozen 32 design doesn't block it.

* **Targets:** `wasm32-wasixv2` (today, `guest/libc/wasixv2/test/run.sh:22,47`) and `wasm64-wasixv2`; separate sysroot library dirs `lib/wasm32-wasixv2`, `lib/wasm64-wasixv2`, as musl ships one arch per build.
* **Arch split, musl style:** `guest/libc/arch/wasm32/` (exists) and `guest/libc/arch/wasm64/`; `src/*/wasm32/` sources gain `wasm64/` siblings only where code differs. The asm bits (`wasixv2_thread_start` in `src/thread/wasm32/clone.c:68-94`, `__wasixv2_set_tls_base`) need `i64` globals/params, so they get per-arch files or a macro for the pointer type. Most C (crt1, sigtramp, vfork, dlopen) should be shared from a common directory `src/*/wasm/` with `uintptr_t`-clean code.
* **Generated bindings per variant:** `syscall.h.in`, `wasixv2_syscalls.h`, `wasixv2_dyn.c`, `wasixv2_asserts.c` and the (newly generated, D7) `wasixv2_ext.h` are generated from each namespace's WIT into its arch dir. The import-module attribute comes from the generator (`wasixv2` vs `wasixv2_64`), never hand-written.
* **Drift checks:** the existing `cargo test -p wasix-codegen --test guest_libc` runs per namespace, and the new ext header check runs per namespace too. The layout asserts compile for both triples (wasm64 in CI as compile-only until a host exists).
* **What the 32 design must not freeze in:** C code relying on `long == int` in ext calls (`crt1.c:37` `int argc = p[0]` is fine; ext prototypes must use `unsigned long`/`uintptr_t`/`size_t` per the WIT alias, and `int` only for fixed s32); libc's `void *` dl handle declarations (`wasixv2_ext.h:79-87`), which must become `uint32_t` to match the fixed-width `dl-handle`; the 16-entry vfork stack and the start block are guest-private and free to differ per arch.
<!-- LEAD:END libc-split -->

## 4. Per-import and per-contract proposals

<!-- LEAD:BEGIN imports-lead -->
Sections give: current state, why change, the proposed `wasixv2` shape (and the `wasixv2_64` shape where it differs), guest and host impact. Keep/drop reasoning for the Python FFI / greenlet rule (Q4) is stated per import.

### startup_size / startup_get

* **Current:** `startup-size: func() -> u32` and `startup-get: func(buf, len: usize) -> s32` (`ext.wit:11-29`). Host: `wlk/crates/kernel/src/lib.rs:1148-1195`, layout `wlk/crates/kernel/src/startup.rs`. `startup_size` can fail (`E2BIG` from `Startup::size()?`, lib.rs:1158), but its `u32` result has no error range; libc doesn't check it (`guest/libc/crt/wasm32/crt1.c:46`). `startup_get` re-draws `AT_RANDOM` and overwrites `process.auxv` on every call (lib.rs:1188-1192). `AT_HWCAP` is hard-coded 0 (startup.rs:18).
* **Why:** D1 (a result type without an error channel); the auxv is the discovery channel (D3) and has to be specified.
* **Proposal (A):** `startup-size: func() -> slong` (size, a multiple of 16, or `-E2BIG`); `startup-get: func(buf: buf, len: usize) -> slong` (0; `-EINVAL` if `buf` is not 16-aligned; `-ERANGE` if `len` is short, as `getcwd`; `-EFAULT`). No flags: the auxv is open-ended, and new process data goes in new `AT_*` entries. Document: each call builds a fresh block (fresh `AT_RANDOM`); the last successful `startup_get` defines `/proc/self/auxv`; argv/env may change between the two calls only through another thread, which libc doesn't have yet at `_start`. If the block grew in between, `startup_get` returns `-ERANGE` and the guest asks for the size again. The block's layout becomes a WIT-documented contract (D5): words are `ulong`; auxv entries: `AT_PAGESZ, AT_CLKTCK, AT_HWCAP, AT_HWCAP2, AT_MINSIGSTKSZ, AT_RSEQ_*`, identity, `AT_SECURE`, `AT_FLAGS`, `AT_RANDOM`, optional `AT_EXECFD`/`AT_EXECFN`, `AT_NULL`.
* **64:** identical, with 8-byte words.
* **Guest:** crt1 checks `n < 0` → trap; retry loop on `-ERANGE`. **Host:** shim result type; HWCAP/HWCAP2/MINSIGSTKSZ emission (`SAVED_AUXV_SIZE`, startup.rs:28, grows).

### thread_spawn (and CLONE_SETTLS, start_block)

* **Current:** `thread-spawn: func(flags: ulong, start-arg: uptr, parent-tid: s32-ptr, tls: uptr, child-tid: s32-ptr) -> slong` (`ext.wit:33-56`); kernel `wlk/crates/kernel/src/thread.rs:280`, the thread path `:205-227`, the process path aliases `pidfd = parent_tid` (`:299-304`); entry `wasixv2_thread_start(tid, start_arg)` (`exec/src/wasixv2.rs:134-146`). libc `__clone` (`guest/libc/src/thread/wasm32/clone.c:96-129`) puts a `start_block` at the top of the stack; the asm entry loads `__stack_pointer` from its offset 0 (`clone.c:76-84`); the dylink host reads its `tls_base` at offset 20 (`policy.rs:209-218`, `mod.rs:1614-1632`).
* **Why:** 32-bit flags (no `CLONE_CLEAR_SIGHAND`, `CLONE_INTO_CGROUP`), no `exit_signal`/`set_tid`/`cgroup`, pidfd aliasing, a hidden layout dependency, and a `tls` meaning inconsistent with fork (§1.4.2). Owner chose the clone3 superset (Q5).
* **Proposal (A):**
  ```wit
  record thread-start {      // @size(8) @align(8); size-versioned (D5)
    arg: u64,                // passed to wasixv2_thread_start; opaque to the host
  }
  thread-spawn: func(args: const-clone-args-ptr, args-size: usize,
                     start: const-thread-start-ptr, start-size: usize) -> slong;
  ```
  * `args` is Linux `struct clone_args` (VER0..VER2 sizes accepted, unknown tail must be zero → `E2BIG`), parsed and validated by the same code as `clone3`, plus: `CLONE_VM` required and `CLONE_VFORK` refused (`EINVAL`; vfork/fork use `clone`/`clone3`). Restrictions beyond Linux (the thread path's `CLONE_FS|CLONE_FILES` requirement) stay implementation restrictions returning `EINVAL`, documented, not structural.
  * `stack`, `stack_size` must be non-zero, and `stack + stack_size` must be 16-aligned and not overflow (`EINVAL`). The host sets the new instance's `__stack_pointer = stack + stack_size`.
  * `CLONE_SETTLS`: `tls` is the new task's `__tls_base` (the wasm analogue of riscv's `tp`; `abi-and-codegen.md:50-52` already makes "what CLONE_SETTLS sets" WASIX-defined). The host sets the `__tls_base` global to it; without `CLONE_SETTLS`, to the caller's *current* live `__tls_base`. The same rule holds for `clone`/`clone3` forks (already, `fork.rs:165-174`) and for the vfork child, whose `__tls_base` the host restores to the parent's value before calling `wasixv2_vfork_return`.
  * The host sets both globals *before* dylink TLS binding (which then reads `__tls_base` instead of guest memory: the v2 `NativePolicy::thread_tls_base` and `START_BLOCK_TLS_BASE` are deleted; the v1 policy keeps its historical +4 read, `lib/wasix/v1-adapter/src/calls/dynamic.rs:131-134`) and before calling `wasixv2_thread_start(tid: s32, arg: uptr)`. `start` is copied at entry; the child doesn't depend on the caller keeping it. `arg`'s pointee lifetime is the guest's business. On wasm32, `arg` must fit in 32 bits (`EINVAL`).
  * Returns the new tid (or pid for a non-`CLONE_THREAD` task) or `-errno`; returning from or trapping in the entry is a group fault (as today, `exec/src/wasixv2.rs:149-151`).
* **64:** same; `clone_args` and `thread-start` are byte-identical; entry `(i32, i64)`.
* **Guest:** `__clone` builds `clone_args`; for `CLONE_SETTLS` it passes `__wasm_thread_tls_base(tp)` as `tls` and keeps `tp` in its private start block. The asm entry no longer reads `__stack_pointer` from memory; the C entry keeps the existing branch (clone.c:63-64): *only with `CLONE_SETTLS`* does it call `__wasm_init_tls(__builtin_wasm_tls_base())` and `__set_thread_area(TP_ADJ(tp))`; without it, the shared current TLS block must not be reinitialized (that would reset the parent's TLS). For `clone()` without `CLONE_VM` plus `CLONE_SETTLS`, libc translates `tp` to the base and runs the same init in the child before `func` (`clone.c:107-111`). The `_Static_assert` at clone.c:53 goes away.
* **Host:** kernel `sys_thread_spawn` takes the parsed `CloneArgs` (shared with `sys_clone3`); exec thread start sets the globals; dylink drops `thread_tls_base`. **v1 isolation:** the v1 adapter's `thread_spawn_v2` (`lib/wasix/v1-adapter/src/calls/thread.rs:20-68`) uses its own layout (`abi/proc.rs:129-136`: stack +0, tls +4) and guest-managed stack/TLS. It must reach the kernel through an internal protocol-neutral spawn request, not through the new v2 validation.

### signal_callback_register (and the signal frame)

* **Current:** `signal-callback-register: func(callback: u32) -> slong` (`ext.wit:60-99`); kernel stores it unvalidated (`wlk/crates/kernel/src/signal.rs:3064-3072`); the frame is written and read by `lib/wasix/exec/src/signal.rs:54-180` from constants (`:11-28`) duplicated in `wasixv2_ext.h:52-62`. The handler's arity is inferred by host reflection of the handler slot (`signal.rs:137-157`).
* **Why:** no per-call extension point for future frame protocols; a bad trampoline is detected only at the first delivery (a fault); the frame layout is prose; table selection differs from the function-table path.
* **Proposal (A):** `signal-callback-register: func(callback: table-index, %flags: u32) -> slong`. `flags` must be 0 (`EINVAL`), reserved for frame-protocol opt-ins (with D4 for module-wide versions). `EINVAL` if `callback` is not a function of type `(i32, i32, i32) -> ()` (64: `(i32, i64, i64) -> ()`) in `__indirect_function_table`. The frame becomes WIT records `ucontext`/`mcontext` (sizes 816/16 on wasm32), with slot semantics as today: 0 handler, 1 flags, 2 SP, 3 TLS base, 4 restart, 5 nparams, 6-15 reserved (host writes 0, guest ignores), 16-31 guest. `AT_MINSIGSTKSZ` is published (D3). One table rule (D7). `rt_sigreturn` stays an `@unsupported` trap import, for table completeness.
* **64:** riscv64-shaped `ucontext` (§3.1 anchors: `uc_sigmask` at 40, `uc_mcontext` at 176, u64 slots, 960 bytes).
* **Guest:** `__wasm_signal_init` passes 0 flags; frame constants come from the generated header. **Host:** validation at registration; generated layout constants.
<!-- LEAD:END imports-lead -->

<!-- ASTRA:BEGIN call-dynamic -->
### call_dynamic

**Freeze classification:** semantic change before freeze; retain the import's parameter/result widths.

**Current contract and defect.** `lib/wasix/codegen/wit/ext.wit:108-126` says strict calls match both buffers and that overlapping argument types must match. The ABI carries only bytes, so it cannot distinguish an i32 from an f32 with the same width. `lib/wasix/exec/src/function.rs:180-243` checks byte counts and captures the function/signature before executing it; it does not receive expected types. Worse, `consumed_input`/`unpack` at :410-444 skip a field that will not fit without consuming bytes, then pass those bytes to a later smaller field. For signature (i64,i32) and four input bytes the result is (0, supplied-i32). Output policy currently also differs between v1 and v2 (:43-58, :361-379); the v1 adapter's policy must remain separate.

**Proposed signature:** unchanged apart from the shared `table-index` alias:
`call_dynamic(function: table-index, values: const-buf, values_len: usize, results: buf, results_len: usize, flags: u32) -> slong`.

* Flags zero is strict. Validate exact argument/result byte counts before executing guest code. Unknown bits return EINVAL.
* Define CALL_DYNAMIC_LAX = 0x2 (owner decision: retain explicit lax mode). Retire the old STRICT bit 0x1: reject it with EINVAL and never reassign it, so old strict callers fail loudly instead of silently becoming lax. Read only the longest prefix of complete arguments that fits; after the first incomplete argument, zero that and every following argument. Discard excess input bytes. Write only the longest prefix of complete result fields that fits, then zero the remaining output-buffer bytes. Never skip a large field and consume a later small one.
* Values are contiguous little-endian bit representations with no inter-field padding: i32/f32 = 4 bytes, i64/f64 = 8, v128 = 16. Preserve floating-point bit patterns. Unsupported value categories fail before invocation; engine limitations use EOPNOTSUPP.
* Remove the impossible type-checking promise. The caller supplies correctly encoded values for the target signature; libffi obtains that encoding from its call-interface description. The caller must synchronize mutable slots and closure updates with invocation. A separately typed call API is an additive possibility, not a prerequisite.
* Callee traps, exceptions and nonlocal jumps propagate. An output EFAULT may occur after the callee had effects; this is not a transactional invocation and callers must not blindly retry it.

**Impact and validation.** Change the v2 buffer policy and generated flag definitions; translate compat-libc's existing strict boolean to the new bit meaning (`lib/wasix/codegen/compat-libc/src/wasix_function.c:20-24`). Preserve v1 behavior. Extend behavioral tests with a mixed-width short input, a short output ending inside a field, zero-length buffers, multi-results, unknown flags, and a side-effecting callee proving strict length rejection happens before execution.

**Guest (libc):** compat-libc `wasix_call_dynamic` maps its `strict` boolean to flags 0 / `CALL_DYNAMIC_LAX`; the wasix-org libffi port passes `CALL_DYNAMIC_LAX` explicitly (it relies on lax today, `ffi.c:709`). **Host:** `lib/wasix/exec/src/function.rs` v2 buffer policy (strict default, prefix rule, retired 0x1 → `EINVAL`); v1 policy unchanged.

**Why kept.** Python ctypes/cffi require runtime-typed foreign calls through libffi. The [WASIX libffi backend](https://raw.githubusercontent.com/wasix-org/libffi/master/src/wasm32/ffi.c) calls this API with lax mode at line 709. Ordinary call_indirect requires a statically known wasm signature; replacing this import would require a generated trampoline/compiler facility or a new engine-level dynamic-call primitive. Keep both strict and explicitly requested lax behavior.
<!-- ASTRA:END call-dynamic -->

<!-- ASTRA:BEGIN reflection -->
### reflect_signature

**Owner decision (Q6): keep, redesigned as below.**

**Freeze classification:** output-layout and signature change before freeze.

**Current contract.** `lib/wasix/codegen/wit/ext.wit:128-142` accepts separate type buffers and a fixed result pointer. `lib/wasix/codegen/wit/types.wit:9692-9706` fixes the result at six bytes, with u16 counts and a cacheability byte. `lib/wasix/exec/src/function.rs:247-297` writes metadata before testing buffer capacities and also writes zero counts on lookup failure. The compat-libc wrapper independently narrows both capacities to u16 (`lib/wasix/codegen/compat-libc/src/wasix_function.c:27-34`). A larger future result cannot safely be written through today's unsized pointer.

**Proposed signature:**
`reflect_signature(function: table-index, argument_types: buf, argument_types_len: usize, result_types: buf, result_types_len: usize, result: reflection-result-ptr, result_size: usize) -> slong`.

The minimum output record is 12 bytes, alignment 4: `{ flags: u32, arguments: u32, results: u32 }`. Output flag bit 0 means the signature at the index is immutable for this image's lifetime; unknown output flags are ignored. The explicit output capacity permits future fields without replacing this import. A result capacity smaller than the baseline record is EINVAL. Write only the supported prefix that fits and zero any caller-provided tail; future fields must be optional for old callers.

On insufficient type-buffer capacity, return EOVERFLOW after writing the required counts and flags, without writing either type array. NULL type pointers with zero capacities permit a size probe. Invalid target/type errors do not invent a successful-looking empty signature. EFAULT may leave partial writes; no atomic-memory-write guarantee is implied. Counts describe value counts, not byte counts.

The selected ABI function table is shared with signal callbacks and closure operations. Cacheability is a lifetime guarantee, not a snapshot of the current type. The host scans every module for guest table.set/table.copy/table.init/table.fill/table.grow targeting the selected table, including aliases. Tables reachable by unverified external imports or embedder mutation hooks are conservatively non-cacheable; exporting the table to the trusted ABI runtime is not itself disqualifying. The ABI-controlled dylink table import is allowed only under this analysis. Reusable closure slots and invalid/empty targets are always non-cacheable. No __wasix_exec_table_stable guest assertion is part of v2.

Once the host reports cacheable=true for an image, table immutability is sealed: later dl_open rejects (ENOEXEC with diagnostic) any module that can mutate previously published slots. Validate before active element segments, start functions or constructors execute; arbitrary active element initializers are writes too. Host publication/rollback and lazy binding must never change the signature of any advertised stable slot. Merely downgrading later reflection answers cannot invalidate caches already held by guests. If these conditions cannot be proved, report cacheable=false. This adds an explicit loader restriction only after a permanence guarantee has been made; test that a late mutating module cannot violate it.

**Impact and validation.** Generate the new host record and C declaration/layout assertions, widen compat-libc capacities/counts, and adapt CPython consumers. Preserve v1's six-byte record through adapter translation with overflow checks. Exercise size probing and retry, minimum/extended output capacities, mutable/reprepared closure signatures, host mutation-analysis failure, late side-module rejection, signature-preserving RTLD_LAZY resolution, and unsupported target types. Lazy slots are rewritten today (lib/wasix/dylink/src/runtime/mod.rs:1346-1404,1495-1504); cacheability requires signature preservation, not write-once function identity. Direct import binding checks exact types (lib/wasix/dylink/src/plan.rs:497-505).

**Guest (libc):** compat-libc `wasix_reflect_signature` keeps its function name, widens its C capacities/counts, and translates to the 12-byte record with `result_size`; the CPython trampoline uses `table-index`-width cache keys. **Host:** `function.rs` reflection writes the sized record; a new module scan (main and side modules) feeds cacheability; the dylink loader enforces the sealed-table rule.

**Why kept; historical evidence.** [Wasmer PR #5653](https://github.com/wasmerio/wasmer/pull/5653), introduced by commit febb4a2a2742d5e17b1ce58a0f39b563555d4ee2, describes selecting a known direct-call signature and caching it to reduce Python syscalls. This is implemented in [CPython's active WASIX branch](https://github.com/wasix-org/cpython/blob/3.13.0-wasix/Python/wasix_trampoline.c#L121): a per-function-index argument-count cache, populated only when cacheable is true, selects direct zero/one/two/three-argument PyObject calls. A miss probes metadata with zero-capacity arrays; success/EOVERFLOW yields the count, other errors yield -1 and a Python RuntimeError. The same source exists on add-pkg-config-support and feat/js-dyncall. [Commit 12969651](https://github.com/wasix-org/cpython/commit/12969651b5f89ca8d01330db6fd5d9a1e00fc414) improves reflection, and [352e6b20](https://github.com/wasix-org/cpython/commit/352e6b20e3946e1fe117e20c63204e8b2409c3b0) adds a dynamic-call fallback. That fallback makes removal functionally possible but loses direct-call caching and still needs porting from its old typed-value API. Strict call_dynamic is not equivalent signature validation: equal-width types are indistinguishable and probing executes a function.

The earlier removal recommendation was based on libffi alone and is withdrawn. Both current libffi branches share twelve ffi.c revisions with no reflection use; cffi main/wasix-1.17.1 likewise had none. Python core trampolines, not ctypes argument inference, justify retention. [wasix-libc PR #75](https://github.com/wasix-org/wasix-libc/pull/75) exposes the wrapper. Local git -S history could not be completed because missing promisor blobs require unavailable repository credentials; upstream commit/API history and source were inspected instead. Port CPython's cache keys to table-index width for wasm64 and explicitly adapt its handling of metadata on errors to the new output contract.
<!-- ASTRA:END reflection -->

<!-- ASTRA:BEGIN closures -->
### closure_allocate / closure_prepare / closure_free

**Freeze classification:** correct lifetime guarantees before freeze; retain signatures.

Use the common `table-index` alias for all backing/closure indices:
`closure_allocate(out: table-index-ptr) -> slong`;
`closure_prepare(backing: table-index, closure: table-index, argument_types: const-buf, argument_types_len: usize, result_types: const-buf, result_types_len: usize, env: uptr) -> slong`;
`closure_free(closure: table-index) -> slong`.

**Current behavior.** The base ABI does not implement closures; dynamically linked images supply them (`lib/wasix/dylink/src/runtime/mod.rs:1880-1930`). They publish table changes to every participating store. `lib/wasix/codegen/wit/ext.wit:148-172` promises an unprepared or freed closure traps. However, the allocation ledger deliberately reuses freed indices (`lib/wasix/dylink/src/runtime/closures.rs:41-47,70-79`): a stale pointer can later name another callable closure. No generation stored in a separate management handle can make an ordinary stale call_indirect distinguish that reuse.

**Normative contract.** Calling an allocated but unprepared slot traps. Free ends the callable identity's lifetime; using a stale pointer after free, including after index reuse, is invalid guest behavior, with no guaranteed trap. The guest must synchronize free/reprepare against in-flight calls and retain the backing function/environment for the duration of all calls. Reprepare may change the signature, so callers must not reuse stale assumptions about the binding. Publication across stores must have a defined completion point: success means every participating store can observe the prepared binding; failure must not report a successfully published new binding. Specify the backing function's exact core-wasm signature and packed-buffer rules using the same definitions as call_dynamic; validate a malformed backing signature during prepare rather than delaying failure to invocation.

Availability is per image/engine; known but unavailable operations return EOPNOTSUPP and discovery advertises eligibility. The current dylink-only implementation is not a permanent ban on static closures. Loader batching, pool sizes and stop-the-world mechanics are implementation details, not ABI requirements. Document the operations as not async-signal-safe. Keep snapshot/checkpoint serialization unspecified until a complete checkpoint API is designed; do not imply that persisting the numeric index alone preserves callable identity across images.

**Impact and validation.** Correct WIT and C docs, use generated index aliases, and preserve v1 adapter compatibility. Validate invocation and reprepare across multiple stores and failure rollback; do not write a test that relies on stale-pointer behavior being safe. Both reflection variants must report reusable slots as non-cacheable.

**Guest (libc):** no signature change; compat-libc and libffi docs state the use-after-free and synchronization rules. **Host:** `closures.rs` validates the backing signature in `closure_prepare` and returns `EINVAL` for an unknown or freed closure (already so in v2); the base ABI keeps `EOPNOTSUPP` (`exec/src/abi.rs:189-229`).

**Why kept.** Python callbacks through ctypes/cffi need libffi closures. The WASIX libffi backend uses allocate, prepare and free to expose a callable table index. A guest cannot mint arbitrary new typed functions with ordinary table.set alone; replacement requires a trampoline generation/compilation facility or equivalent engine support. The existing three operations cover allocation before binding and explicit lifetime management; none is redundant with Linux thread/futex calls.
<!-- ASTRA:END closures -->

<!-- ASTRA:BEGIN contexts -->
### context_create / context_switch / context_destroy

**Freeze classification:** change invalid-destroy behavior and specify lifecycle/process/signal interactions before freeze; retain signatures.

`context_create(entry: table-index, id: u64-ptr) -> slong`,
`context_switch(id: u64) -> slong`,
`context_destroy(id: u64) -> slong`.

**Current behavior.** `lib/wasix/codegen/wit/ext.wit:194-211` describes fresh wasm stacks with guest-managed shadow stacks. `lib/wasix/exec/src/function.rs:128-176` checks native context availability and a void-to-void entry signature. `lib/wasix/exec/src/contexts.rs:35-60,139-190` assigns monotonically increasing IDs within a task-owned group, reserves zero for the main context, makes switching to the current context a no-op, and refuses destruction of main/current. Destroying an absent nonzero ID is currently idempotent. Entry return is a terminal fault, not a resumption of the context that first switched to it (:562).

**Normative lifecycle.** IDs belong to one task/image context group and cannot be transferred to another thread, exec image or independently restored process. Contexts share linear memory, tables and wasm globals; the guest manages the shadow stack/TLS state it wants to switch. A successful switch returns only when that suspended invocation is resumed. Unknown switch IDs fail EINVAL. Destroy(main/current), unknown IDs and already-destroyed IDs fail EINVAL. This deliberately changes today's idempotent absent-ID behavior, consistently with the v2 handle-release rule; preserve historical v1 behavior in its adapter. Entry return/trap and exit/exec behavior must be explicit, including termination/retirement of sibling suspended contexts. Unsupported engine, retired group and borrowed-vfork context operations use EOPNOTSUPP.

Existing process restrictions are real, not missing checks: `lib/wasix/exec/src/lib.rs:317-329` permits process creation only from the main context, `wlk/crates/kernel/src/process.rs:1284-1287` rejects other contexts before creating a child, and `lib/wasix/exec/src/contexts.rs:203-206` rejects operations while an instance is borrowed by a vfork child. State that only the active main execution path is inherited by fork; suspended context IDs do not identify child contexts, even if copied guest memory retains their integers. After exec all old context identities are invalid.

Signal callbacks may run on the active context, including a non-main context. While any signal-delivery frame is active on the task, `context_switch` and `context_destroy` return EOPNOTSUPP before changing context state, including a switch to the current context. This prevents suspending the host delivery frame and its signal-mask restoration. Implement a per-task delivery nesting counter around `lib/wasix/exec/src/signal.rs:54-69`, with a drop guard tied to the originating task: nested delivery increments it, and normal return, error, cancellation or a `siglongjmp` crossing that delivery frame decrements it. A jump within a handler leaves its enclosing delivery active. `context_create` is outside this new rejection rule; no broader async-signal-safety guarantee is implied. Capability bits describe per-image eligibility, so an advertised context/fork feature can still return EOPNOTSUPP in a forbidden execution context.

**Impact and validation.** Change invalid-ID destruction and reject switch/destroy during signal delivery, then align specification and adapter behavior. Cover switch/return, invalid destruction, exit/exec from a sibling, non-main fork rejection, main-context fork with suspended siblings, and vfork operation rejection. Exercise handlers on main/non-main contexts, nested delivery, jumps within and out of a handler, and error/cancellation cleanup; after the last delivery exits, switching must work again. Bound asynchronous waits; validate observable outcomes rather than internal scheduler details. A future context options record or richer return-to-context policy can be additive; do not add meaningless flags to every existing destroy/switch call.

**Guest (libc):** compat-libc `wasix_context.c` and greenlet handle `EINVAL` from a double destroy and `EOPNOTSUPP` inside handlers; libc `swapcontext` reports them as errno. **Host:** `contexts.rs` returns `EINVAL` for absent ids; `exec/src/signal.rs` keeps a per-task delivery nesting counter (drop guard) that `function.rs` checks before `context_switch`/`context_destroy`.

**Why kept.** Greenlet needs multiple suspended wasm call stacks on one OS task while preserving Python's thread-state model. The context family supplies creation, transfer and retirement; Linux threads plus futexes would change TLS/thread identity and are not an equivalent replacement. A future standardized wasm stack-switching/toolchain facility could replace the implementation, but is not assumed in the frozen baseline. Keep the surface only for this execution need; do not broaden it into general host scheduling controls.
<!-- ASTRA:END contexts -->

<!-- LEAD:BEGIN imports-lead-2 -->
### checkpoint: removed

* **Current:** `checkpoint: func() -> slong` (`ext.wit:174-182`); no kernel override (default `ENOSYS`, `wlk/crates/syscalls/src/generated.rs:279`); no C declaration anywhere; listed in wasixcc's `asyncify-imports` (`docs/architecture/execution.md:199-201`).
* **Decision (owner, Q2):** remove from `ext.wit`, the generated trait and shims, the asyncify-imports list and the docs. A designed checkpoint API (flags, target handle, journal semantics) can be added later as a new import. **64:** not reserved.
* **Why:** dead import whose fully specified contract (0/1 returns, `-EINVAL` for uninstrumented frames, no flags or target) would almost certainly be wrong once checkpointing is designed.
* **Guest:** nothing to change (no libc declaration exists; `wasix_proc_checkpoint()` named in `ext.wit:181` was never written); wasixcc drops `checkpoint` from `asyncify-imports`. **Host:** delete from `ext.wit`, regenerate (trait default, shim, goldens); v1 `proc_snapshot` keeps returning `NOTSUP` through its adapter.

### stack_save / stack_restore (asyncify setjmp/longjmp): kept

* **Current:** `stack-save: func(snapshot: stack-snapshot-ptr, val: s32-ptr) -> slong`, `stack-restore: func(snapshot, val: s32)` `@noreturn` (`ext.wit:184-193`); swapped in only for asyncify modules (`exec/src/fork.rs:49-90,205-260`); others get the generated `ENOSYS` default (restore traps). The snapshot is 24 opaque bytes (`types.wit:10415-10421`; host encodes slot/generation/level, fork.rs:217-221). A bad snapshot address traps (fork.rs:250-256).
* **Why keep (Q4):** the asyncify sysroot exists for `fork` (bash and other forking shells); Binaryen asyncify can't instrument wasm exceptions, so that sysroot can't use EH-based setjmp (`execution.md:192-201`), and libc's vfork return also longjmps through it. Python itself uses the EH sysroot and doesn't need these imports. Owner decision Q8: frozen in v2, host support optional and discoverable (`EOPNOTSUPP` + `AT_HWCAP2` bit 5); retiring the sysroot is decided separately later and needs no ABI change.
* **Proposal (B, plus the D2 code change):** signatures unchanged. `stack_save` on a non-instrumented module → `-EOPNOTSUPP` (from ENOSYS); if writing `snapshot` faults (after the unwind/rewind that saved the stack, fork.rs:217-221), the host discards the saved slot and returns `-EFAULT` instead of trapping; if writing `val` faults on the restore path (fork.rs:224, inside the resumed `stack_save`), the resumed `stack_save` returns `-EFAULT` and libc's setjmp wrapper aborts (a `setjmp` return value can't carry an error). Normative: a snapshot may be restored only on the same thread (instance) and while the `stack_save` frame is live; anything else is a fault (as a corrupt `jmp_buf`). Snapshots don't survive `execve`; after `fork` the child's copies are valid in the child for frames it inherited. The deepest supported stack is the host's unwind buffer (1 MiB per instance today); exceeding it faults. Document that, without an ABI.
* **64:** same; the snapshot is byte-identical (fixed u64 fields).
* **Guest:** `src/setjmp/wasm32/{setjmp,longjmp}.c` (asyncify sysroot) treats a negative resumed `stack_save` result as fatal (`a_crash`); the EH sysroots are unaffected. **Host:** `exec/src/fork.rs` maps snapshot-write faults to `-EFAULT` and discards the slot; the non-asyncify default changes from the generated `ENOSYS` to an `EOPNOTSUPP` override for wasixv2 instances.

### dl_open / dl_sym / dl_close / dl_next_init: kept, cleaned up

* **Current:** `ext.wit:213-282`; host `lib/wasix/dylink/src/runtime/{load.rs:224-280, mod.rs:2165-2320}`; libc `guest/libc/src/ldso/wasm32/`. Defects: `caller_addr != 0` → `EOPNOTSUPP` (load.rs:240-255, mod.rs:2177-2185) although documented as selecting the runtime path / RTLD_NEXT base; `RTLD_DEFAULT` → `EINVAL` (mod.rs:2207-2210) although documented; undocumented limits (file/symbol 4096, search path 65536, load.rs:272-276) reported as `EFAULT`; `dl_next_init` writes a table index through `uptr-ptr`; non-dynamic images get `ENOSYS` (`exec/src/abi.rs:254-319`); libc declares handles `void *` (`wasixv2_ext.h:78-87`).
* **Why keep (Q4):** CPython extension modules (and libffi-using ones) are side modules loaded with `dlopen`; no Linux syscall covers it (the loader is userspace on Linux, but here the host must instantiate code).
* **Proposal:**
  * Signatures unchanged except `dl-next-init: func(ctors: table-index-ptr) -> slong` (A on paper; wire-identical on wasm32).
  * `caller-addr` (kept, Astra and lead agree): "a *linear-memory data* address inside the calling module's data (such as its `__dso_handle`), or 0 for the main program". Data only: table indices and memory addresses overlap numerically, so a code pointer would be ambiguous. Hosts may return `-EOPNOTSUPP` (with a message) for a non-zero value they cannot attribute; the future `RTLD_NEXT` and `$ORIGIN` resolution use it. libc keeps passing 0 until the host supports it.
  * `RTLD_DEFAULT` (handle 0) is implemented as the global scope (what handle 1 already computes, mod.rs:2212-2218). `RTLD_NEXT` → `-EOPNOTSUPP` until `caller-addr` is supported.
  * Flags: unknown bits → `-EINVAL`; known but unsupported modes → `-EOPNOTSUPP` (D2). Strings over the limits (4096 for `file`/`symbol`, 65536 for `search-path`, now in the WIT) → `-ENAMETOOLONG`.
  * Non-dynamic image: `dl_open/sym/close` → `-EOPNOTSUPP`; `dl_next_init` → 0 (empty queue).
  * `err`: on any failure except `EFAULT` on `err` itself, the host writes at most `err_len - 1` message bytes plus a NUL (nothing if `err_len` is 0).
  * `dl_close`: D8. `dl-handle` stays an opaque `u32` with fixed sentinels: 0 = `RTLD_DEFAULT`, `0xffffffff` = `RTLD_NEXT`, 1 = main program. libc's C declarations use `uint32_t`; it converts at the API, mapping `RTLD_NEXT == (void *)-1` explicitly to the sentinel (zero-extension elsewhere, which matters on wasm64).
  * `dl_next_init`: 1 = took one (`*ctors` is 0 if the module has no constructors), 0 = empty, `-errno`; the sequencing contract (libc drains after every successful `dl_open` and before `main`, under its own lock) stays normative.
* **64:** same names; `dl-handle` stays `u32`, and `addr`/`ctors` outputs are u64.
* **Guest:** `guest/libc/src/ldso/wasm32/{dlopen,__dlsym,dlclose}.c` and the generated ext header: `uint32_t` handles with explicit `RTLD_DEFAULT`/`RTLD_NEXT` mapping, `ENAMETOOLONG` mapped to a `dlerror` text; `RTLD_DEFAULT` lookups now succeed instead of failing in libc. **Host:** `dylink/src/runtime/mod.rs` `dl_sym` handles handle 0 as the global scope; `load.rs` splits unknown-bit `EINVAL` from unsupported-mode `EOPNOTSUPP` and reports length overruns as `ENAMETOOLONG`; `exec/src/abi.rs` defaults move to `EOPNOTSUPP`; the error-buffer rule is applied uniformly through `load::report`.

### Guest exports: _start, wasixv2_thread_start, wasixv2_vfork_return

* **Current:** names in prose (`ext.wit:48-50`, `syscalls.wit:796`) and host constants (`exec/src/thread.rs:196`, `process.rs:1443`); `wasixv2_vfork_return` is documented as taking a child *tid* but receives the child's *pid* (`process.rs:1444-1464`; equal for a single-threaded vfork child, but wrong in the contract).
* **Proposal (D7):** exported interface in WIT: `wasixv2-thread-start: func(tid: s32, arg: uptr)` (noreturn by contract), `wasixv2-vfork-return: func(child: pid)` (noreturn; unwinds to the vfork point). Use-conditional validation (D7). `_start` returning is a fault (as today; Linux faults a returning ELF entry).
* **Why:** these names and signatures are as frozen as any import, but today live only in prose and host string constants, unvalidated until first use, with a wrong parameter name.
* **Guest:** prototypes come from the generated header (`clone.c` asm entry, `vfork.c:62-68`); no behaviour change. **Host:** generated export descriptors replace `THREAD_ENTRY`/`VFORK_RETURN`; use-conditional checks before spawn/vfork (D7).
* **vfork depth:** libc's 16-entry vfork stack (`guest/libc/src/process/wasm32/vfork.c:25`) is guest-private; no ABI.
<!-- LEAD:END imports-lead-2 -->

## 5. Linux-mirroring syscalls: quick re-check

<!-- ASTRA:BEGIN linux-pass -->
### Linux-mirroring syscall quick pass

This was a bounded review of declarations and high-risk width/process contracts, not an exhaustive semantic certification of all 315 imports. No new definite Linux syscall signature defect was found beyond the custom process/TLS contracts covered elsewhere.

Retain the deliberate adaptations documented in `lib/wasix/codegen/wit/README.md:18-34`: merged i64 arguments, i64 lseek result, byte-offset mmap, riscv32 numbering, and wasm-specific process entry/return. Do not gratuitously add flags or size fields to Linux structs or change Linux errno behavior to fit extension conventions. The existing clone3/openat2 size mechanisms remain the model for genuinely extensible records.

Two checks deserve explicit freeze gates:

1. Pin an exact Linux source revision and UAPI snapshot as the definition reference, not merely a moving “Linux” name or the reported 7.2.0-wasixv2 release. Generate a declaration/layout/constant comparison against that pinned source and the libc wrappers. Each deviation must be an explicit, reviewed entry. A typed wasm import cannot gain Linux's newly used syscall-register arguments without changing its type: `bpf` already has five parameters here (`lib/wasix/codegen/wit/syscalls.wit:1941-1947`), matching [the modern Linux implementation](https://linux.googlesource.com/linux/kernel/git/torvalds/linux.git/+/22430ae5d90ab288b0ee2ad99ae941f4a666b694/kernel/bpf/syscall.c). Do not promise perpetual same-name arity parity with all future Linux revisions; future changes use the existing sized input where possible or an additive new operation.
2. Run the existing layout/codegen and guest import tests against actual generated libc calls. Include merged 64-bit arguments and high-bit pointer returns: success/error discrimination uses the Linux reserved -errno range, not a blanket signed-result-negative test. Explicitly document the top-of-address-space error-value reservation, including mmap/brk/shmat, and the distinct i64 lseek return.

Thread creation must reuse clone3's validated arguments without extending Linux-owned clone_args with WASIX tail fields. The current thread path has stronger sharing restrictions (`wlk/crates/kernel/src/thread.rs:205-227,310-317`); those are documented implementation limitations, not a reason to narrow the new structural ABI. Separate pidfd and parent_tid destinations avoid the legacy alias restriction (`wlk/crates/kernel/src/process.rs:1289-1294`). Context restrictions and wasm-specific CLONE_SETTLS meaning must be included in raw clone/clone3 documentation, not only the pthread wrapper.
<!-- ASTRA:END linux-pass -->

## 6. Considered and rejected

<!-- LEAD:BEGIN rejected -->
| Considered | Rejected because |
|---|---|
| Threads through plain `clone3` with `CLONE_VM` (no custom import) | `clone_args` has no slot for the entry argument; putting it at a fixed place on the new stack recreates the hidden-layout problem. Linux owns `clone_args` growth, so a WASIX tail would collide with future Linux fields. `thread_spawn` takes `clone_args` verbatim instead. |
| An explicit `tls_base` field in `thread-start` | Unnecessary once `CLONE_SETTLS` means "the child's `__tls_base`" on every path (K2). |
| A mandatory feature-query import now | Auxv covers per-image eligibility (D3) and old hosts answer "absent" correctly; a `riscv_hwprobe`-style query stays possible as an addition. |
| A sized-request shape for `startup_get` | The auxv is open-ended; new process data goes in new `AT_*` entries. |
| A flags argument on every extension | Free/destroy operations are intrinsically fixed (D5); flags go where future modes are plausible (`thread_spawn`, `signal_callback_register`, `call_dynamic`, `dl_open`). |
| Declaring reserved/zero tails on Linux structs | Linux owns those layouts; WASIX tails would break the "riscv layout == wasm32 layout" assertion and collide with future Linux growth. |
| Mechanically widening the 32 WIT for wasm64 | Owner decision: own WIT, designed on its merits, riscv64-shaped (§3). |
| `table-index` = u32 in both namespaces | LLVM's wasm64 target uses a 64-bit table, and function pointers reach `call_indirect` as `i64`; a u32 ABI would force truncation in libc (§3). |
| Removing `caller-addr` from `dl_open`/`dl_sym` | It is the provenance hook `RTLD_NEXT` and `$ORIGIN` need; adding it later would need replacement imports. Kept with defined data-address semantics. |
| Removing `stack_save`/`stack_restore` | The asyncify sysroot (fork) can't use EH setjmp; owner decision Q8 keeps them frozen, with host support optional. |
| Removing `context_*` | greenlet (Wasmer ships it on these) has no other primitive until engines ship wasm stack switching; threads+futex would break CPython's thread-state/TLS assumptions. |
| Removing `reflect_signature` | wasix-org CPython's trampoline (`Python/wasix_trampoline.c`) depends on it for its direct-call fast path (owner decision Q6: keep). |
| Making `context_destroy` idempotent (documenting today's behaviour) | Hides double frees; D8 makes all releases `EINVAL` on unknown handles, v1 maps back. |
| A guest-declared table-stability export (`__wasix_exec_table_stable`) | No toolchain emits it, and a guest assertion is unverifiable; the host derives cacheability by scanning instead (reflection section). |
| Merging `startup_size` into `startup_get` (one call returning the size on a short buffer) | Saves an import but overloads a positive result; the two-call shape with `-ERANGE` is clearer, and both are fixed now anyway. |
| A generic `ioctl`-style escape import for future extensions | Untyped and unvalidated; contradicts the typed-imports rule. Additions are new typed imports. |
<!-- LEAD:END rejected -->

## 7. Open questions (all settled)

<!-- LEAD:BEGIN open -->
All open points are settled. Outcomes (owner decisions marked):

1. **WIT64 timing (settled, technical):** not on the freeze critical path. The WIT64 drafts land in a follow-up PR after the `wasixv2` freeze tag. Step 1's codegen must already take the namespace as a parameter (module name, alias widths, per-namespace `@size/@align`), so nothing in the 32 freeze blocks the 64 one.
2. **Asyncify lifetime (owner decision Q8):** `stack_*` stays in the frozen ABI with optional, discoverable host support; sysroot retirement needs no ABI change and is decided later.
3. **`CLONE_THREAD` requiring `CLONE_FS|CLONE_FILES`** (`wlk/crates/kernel/src/thread.rs:205-227`) **(settled):** stays a documented `EINVAL` restriction. Accepting more flag combinations later is compatible (fewer errors), so it can be relaxed after the freeze.
4. **Bit assignments (settled):** the descriptor baseline is version 1 with **no** `required`/`optional` bits defined (all reserved; unknown required bits are rejected, D4). The D3 `AT_HWCAP`/`AT_HWCAP2` lists become normative when step 1 writes them into the WIT as flag sets; unassigned bits are reserved and zero, and new bits are appended. Emission is additive, so this doesn't gate the freeze, but a bit's number is frozen once any host emits it.
5. **Context operations inside signal handlers (settled):** `context_switch`/`context_destroy` return `EOPNOTSUPP` while a signal-delivery frame is active on the task, instead of undefined behaviour. A per-task delivery nesting counter is decremented by a drop guard, so a `siglongjmp` that unwinds through the host frame restores it (see the contexts section).
<!-- LEAD:END open -->

## 8. Implementation order

<!-- LEAD:BEGIN order -->
Each step is one commit series under the `docs/workflows/abi-changes.md` one-commit rule (WIT, generated code, host, libc and docs together). All A-class steps must merge before the freeze tag.

1. **Codegen groundwork:** `table-index` alias; WIT records for the signal frame, startup block and `thread-start`; an exported `guest` interface plus `@required-exports`; generate `wasixv2_ext.h` with a drift test (D5-D7); host parsing and rejection of the `wasixv2.abi` section (D4). No behaviour change for current modules.
2. **Errno and result fixes:** `startup_size`/`startup_get` → `slong`; ENOSYS → EOPNOTSUPP moves; `stack_save` EFAULT; `dl_*` ENAMETOOLONG; D8 handle release (`context_destroy`). libc crt update.
3. **Remove `checkpoint`** (WIT, trait, shims, asyncify-imports, docs).
4. **`CLONE_SETTLS` = `__tls_base` + new `thread_spawn`:** kernel clone3 parsing shared with the new request; exec sets globals before dylink binding; dylink drops the offset-20 read (v2 only); v1 adapter moves to the internal spawn request; libc `__clone` and its entry. Tests: thread with and without SETTLS, dylink main-TLS import in a new thread, fork+SETTLS, vfork restoring `__tls_base`.
5. **`signal_callback_register(callback, flags)`** with registration-time validation and one table rule; `AT_MINSIGSTKSZ`.
6. **`call_dynamic` strict default + LAX prefix rule**; the v2 libffi port passes LAX explicitly (coordinate with wasix-org/libffi). **Reflection** redesign (Q6: keep) with scanner-backed cacheability and the sealed-table loader rule.
7. **`dl_*` cleanup:** `RTLD_DEFAULT`, `caller-addr` semantics, `table-index` output, error-buffer rule; libc `uint32_t` handles.
8. **Contract docs (B):** closures (use after free = UB), contexts (guards, entry return = fault, `EOPNOTSUPP` inside signal handlers, `EINVAL` on a double destroy), stack_* (same-instance rule).
9. **Freeze tag for `wasixv2`.**
10. **Additive, any time after:** auxv HWCAP/HWCAP2 bits, emission of the `wasixv2.abi` descriptor by crt (ideally before the first release so all binaries carry it; host *parsing and rejection* belong to step 1), the WIT64 drafts plus codegen and layout tests and the host's "not implemented" refusal of `wasixv2_64` modules, the libc `wasm64-wasixv2` arch skeleton.
<!-- LEAD:END order -->

## Implementation notes / deviations

Choices made while implementing §8 steps 1–8 on branch `wasixv2-abi-freeze`, where the
proposal left room or where the code required a smaller or different step.

### Steps 1–5

- D4 duplicates: a compiled wasmer Module keeps one custom section per name, so "more than one wasixv2.abi section" is detected where the host sees image bytes (execve binfmt check, Abi::matches_image, dylink side modules, and `Machine::run_process`, review fix); a precompiled module given to `Machine::run_module` is checked as compiled. A refused descriptor is reported as `ExecError::Descriptor` with the reason; the version is checked before unknown trailing fields; bytes past `size` are ignored (now stated in the WIT).
- D7: declared guest exports are type-checked when the ABI is selected, before instantiation (review fix), so a mistyped module runs no start function first.
- D7 use-conditional checks: the execution layer tells the kernel which guest entries the image exports through a new `Caller::with_guest_entries(GuestEntries)` (like `with_process_fork_allowed`); kernel returns EOPNOTSUPP in thread_spawn (no wasixv2_thread_start) and CLONE_VM|CLONE_VFORK (no wasixv2_vfork_return) before creating a task. Present-but-mistyped declared exports fail at bind (ExecError::ExportType).
- Generated ext header: WASIX-own types moved from types.wit into ext.wit (dl-handle, dl-special-handle, wasm-value-type, call-dynamic-flags, reflection-result, stack-snapshot) so the header owns them; Linux/musl types stay in types.wit and are asserted only. dl-special-handle constants renamed WASIXV2_DL_DEFAULT/NEXT (avoid clashing with dlfcn.h's RTLD_*), plus WASIXV2_DL_MAIN = 1. `@c(void *)` dropped from dl-handle (fixed-width u32).
- Signal frame: `ucontext`/`mcontext` records in types.wit (asserted against musl's ucontext_t/mcontext_t); the 16-byte alignment of riscv's FP envelope needed a new record annotation `@aligned(N)`.
- Step 2, `context_destroy`: the v1 adapter keeps v1's idempotent release through `GuestFunctionOperations::with_idempotent_context_destroy` (the parallel of `with_idempotent_closure_free`); main/current still fail with EINVAL there, as before.
- Step 2, `dl-open`/`dl-sym` limits: the host's `read_cstr(max)` counts the NUL, so the WIT documents "with its NUL longer than 4096/65536 bytes" (PATH_MAX semantics).
- Step 2, fork through `clone` without asyncify keeps ENOSYS: it is a Linux syscall (Linux's nommu answer), not a WASIX extension; K9's EOPNOTSUPP moves are the extension imports listed in D2.
- Step 4, v1 isolation: the "internal protocol-neutral spawn request" is `Control::spawn_thread(caller, ThreadSpawn)` (wlk_syscalls). It skips the v2 argument validation but not the syscall-entry layer: a tracer and seccomp see it as the `clone(flags | exit_signal, arg, parent_tid, tls, child_tid)` it was before (review fix; the first implementation bypassed the entry layer, a seccomp fail-open). Kernel unit tests use the same request through a `tests::thread_spawn` helper; the real `thread_spawn` decoding has its own table-driven test.
- Step 4, `GuestAction::StartThread` carries a `ThreadStart { arg, registers: Option<ThreadRegisters { stack_pointer, tls_base: Option<u32> }> }`. `tls_base: None` (no CLONE_SETTLS) is resolved by exec to the creator's live `__tls_base` when it processes the action on the creator's instance (new `AbiInstance::tls_base` hook, also used by fork and the vfork restore).
- Step 4, dylink binds the main's TLS variables to `ThreadStart.registers.tls_base`, the same value exec writes to `__tls_base` just after (in the base instance's `start_thread`); the order "globals before binding" is therefore equivalent rather than literal. `LoadPolicy::thread_tls_base` now takes the `ThreadStart`; the v1 policy keeps its +4 read of `arg`.
- Step 4, the thread path of `thread-spawn` refuses `set_tid` and `CLONE_INTO_CGROUP` (EINVAL), besides the existing CLONE_FS|CLONE_FILES requirement: implementation restrictions, documented in the WIT.
- Step 4, a module counts as having the thread entry (`GuestEntries::thread_start`) only if it also exports `__stack_pointer` and `__tls_base`, which the host must set; otherwise `thread-spawn` is EOPNOTSUPP before any task exists.
- Step 4, ptrace/seccomp see `thread_spawn` as the `clone` (riscv32 nr 220: `flags | exit_signal`, stack top, parent tid or pidfd pointer, `tls`, child tid pointer) that asks for the same task whenever there is one (flags and `exit_signal` within 32 bits, no `set_tid`, not `CLONE_PIDFD` with `CLONE_PARENT_SETTID`), else, or when `clone_args` cannot be read or is invalid, as `clone3` (nr 435, pointer and size). This keeps flag-filtering policies that answer `clone3` with `ENOSYS` (Docker's default, systemd) working, since v2 libc has no `clone` fallback. The entry layer copies `clone_args` once, before the filters, and the call uses that copy (no TOCTOU). Without a tracer or filter, `/proc/<pid>/syscall` still shows the `clone3` form, which needs no memory read. Documented in `ext.wit` (`thread-spawn`).
- Step 4, the native runner (`wlk-native`) has no `clone_args` in its guest's memory for a native `clone`: it builds them (and an empty `thread-start`) in supervisor-local scratch memory and passes a placeholder 16-byte stack that only satisfies the checks, since the native thread keeps its native stack. Like libc, it drops `CLONE_DETACHED` (musl's `pthread_create` passes it; clone3 refuses it).
- Step 4, vfork honours `CLONE_SETTLS` (review fix): `GuestAction::SwitchTask` carries the child's TLS base, which exec sets at the switch after saving the parent's; the parent's is restored before `wasixv2_vfork_return`. The raw `clone`/`clone3` docs in `syscalls.wit` now state the TLS rule, the vfork restore, `child: pid` and the main-context rule.
- Step 4, the thread path's restrictions are listed in `thread-spawn`'s doc (only `CLONE_SYSVSEM`, `CLONE_SETTLS`, the tid flags, `CLONE_UNTRACED` and `CLONE_IO` besides the required set; `CLONE_PIDFD`, `CLONE_PARENT`, `set_tid`, `CLONE_INTO_CGROUP` are `EINVAL`), as is clone3's pidfd write before a late failure.
- Step 4, libc `clone()`: `exit_signal` is zeroed for `CLONE_PARENT` too, a NULL stack and `CLONE_PIDFD|CLONE_PARENT_SETTID` are `-EINVAL` before anything is written, and `struct clone_args_v0` has layout asserts.
- Step 4, libc's `clone()` conveys only the top of the stack, so `clone_args.stack`/`stack_size` describe the 16 bytes below the (aligned) top; only their sum is used.
- Step 5, validation path: `signal-callback-register` checks the trampoline through the call's function authority (`FunctionOperations::function_signature`, new; generated shim attaches it as for `call_dynamic`). Without that authority the kernel answers ENOSYS (the "no capability" rule). The v1 adapter and the native runner, whose delivery does not call a wasm trampoline, record theirs unchecked through `Control::set_signal_trampoline` (protocol-neutral, like `spawn_thread`). Kernel tests that only need a registered trampoline use it too.
- Step 5, one table rule: `TableMetadata::bind` (v2) uses `__indirect_function_table` only and no longer reads `__wasix_exec_table`/`__wasix_exec_table_stable`; v1 reads its own stable flag. v2 cacheability is derived from source analysis (see step 6).
- Step 5, `AT_MINSIGSTKSZ` = 1088: `ucontext` 816 + `siginfo` 128 + red zone 128 + 16 alignment.
- Step 5, `__stack_pointer` is required for a new `signal` use (review fix; it was annotated `process` but never enforced): `signal-callback-register` returns `EOPNOTSUPP` when the image has none (`GuestEntries::signal`), and a thread start needs it too. Requiring it for every process was not an option: a PIE main imports `env.__stack_pointer` and `env.__indirect_function_table`, and wasm-ld cannot re-export them. The host therefore counts a required global or table imported from `env` as present (its loader supplied it) and resolves `__stack_pointer` and the table through the instance's imports for signal delivery and thread start. Before this, dynamically linked v2 programs got `EOPNOTSUPP` from `pthread_create` and could not have signals delivered. `GuestEntries` is derived from the generated `required_for` data. libc's `__wasm_signal_init` records registration failure without terminating the process. The first subsequent installation of a real handler warns once on stderr using a raw write, preserving errno; default/ignored dispositions and queries do not warn.

### Step 6 (call-dynamic strict default, sized reflection)

- Ordinary syscall entry copies guest-entry eligibility cached at ABI bind time, without
  virtual dispatch. The decoded spawn snapshot is allocated only when a traced/filtered
  spawn needs it, keeping its mutex and clone payload out of ordinary call records. Its
  call-scoped ownership, matching and single-consumption rules are unchanged.
- `reflection-cacheable` is now implemented before the freeze. The initial implementation
  conservatively returned false because `Abi::bind` receives a compiled module without its
  source; that was safe but left CPython's direct-call cache disabled. The source-aware run
  and exec paths, including SDK byte-backed command admission, now scan borrowed module
  bytes once and retain only two proof bits with the selected image. Cached side-module metadata retains the same proof, without another
  source buffer. No guest execution instrumentation or per-reflection scan/allocation is
  added. Reflection checks a compact state and an O(1) reusable-slot set.
- The scan rejects guest writes to the selected table (`table.set/copy/init/fill/grow`),
  including atomic writers, untrusted imports and extra exported aliases. ABI-owned dynamic
  table imports are allowed;
  active elements must be relative to the loader's `__table_base`, with the existing placement
  validation confining them to reserved slots. Initial function references must reproduce
  the same signature in every thread instance. A cacheable report seals the image atomically
  against future loader admission. `dl_open` then returns `ENOEXEC` with a diagnostic for any
  unproven dependency, before instantiation, active elements, start functions or constructors.
  Loading a writer before any promise is allowed and makes all subsequent reports false.
  Host closure slots remain non-cacheable even after free/reprepare; host lazy binding must
  preserve function types. Ordinary signature checks and `call_dynamic` do not seal the image.
- Limitations are conservative: compiled-only `run_module`/admitted-module entry points,
  unverified instantiation hooks, missing source and unrecognized table arrangements report
  false. `InstanceExtension::preserves_table_signatures` is a trusted host capability,
  default false. Only the audited wasm C-API extension opts in: it reads the ABI table for
  callback lookup, but never exposes that table or the original instance in its guest handle
  map; C-API table mutation targets separately created tables. Thus the CLI's always-registered
  C-API extension does not disable CPython's cache. Tests cover inactive and active C-API
  bindings, mutation of a C-API-created table, unknown-hook fallback, and SDK byte admission.
  Private-table writes do not disqualify an independently proven ABI table. Future support
  for additional safe layouts can improve caching without changing the ABI.
- The JS engine may return a placeholder `() -> ()` for table functions lacking type
  metadata. Reflection, dynamic invocation and callback validation reject those entries
  with `EOPNOTSUPP`, before reporting counts/cacheability or invoking the target. Verified
  exported/host functions and active element initializers, including real empty signatures,
  remain supported. The browser
  facade lifecycle test executes both cases and delivers a signal through a known callback.
  Unexported callbacks from active element initializers work today. Other entries populated
  at runtime require verified engine metadata; libc's unavailable-delivery warning applies
  when its callback has no verified type.
- `reflect-signature` zeroes a record's tail in bounded chunks and first writes the record's
  last byte, so a record reaching past memory is `EFAULT` before anything is written (review
  fix: a guest-sized host buffer before); `call-dynamic` checks its flags before the lookup.
- The v1 adapter keeps v1's buffer packing (a partial trailing value is read/written) through
  `CallBufferPolicy { prefix_values: false }`; only v2 uses the whole-value prefix rule.
- The v1 adapter's 6-byte reflection record is translated from the 12-byte one; a count above
  `u16::MAX` is `EOVERFLOW`. On other errors v1 still writes zero counts, with `cacheable` set
  for an empty slot of a stable table, as before (`GuestFunctionOperations::slot_cacheable`).
- compat-libc's `wasix_reflection_result_t` keeps `uint8_t cacheable` and widens `arguments`
  and `results` to `uint32_t`; the capacities become `size_t`.

### Step 7 (dl_* cleanup)

- Every defined `dl-flags` bit is supported by the host, so the D2 split has no
  "known but unsupported mode" today: unknown bits and a mode without `RTLD_LAZY`/`RTLD_NOW`
  are `EINVAL`; the only `EOPNOTSUPP` is a non-zero `caller-addr` (dl-open/dl-sym) and
  `RTLD_NEXT`. libc still rejects a missing binding mode itself before calling the host.
- The `RTLD_DEFAULT`/`RTLD_NEXT` handle mapping applies to the v2 handle policy only; the v1
  adapter keeps its resident handles, where handle 0 already meant "all modules".
- `dl-next-init` already returned 0 on non-dynamic images and the `table-index-ptr` output
  and ENAMETOOLONG limits landed in steps 1–2; step 7 adds only the flag split, the handle
  sentinels, the `err` rule in the WIT and the libc mapping.
- `load.rs`'s "host constructors without an unwind" refusal, an internal invariant of the v1
  path, now reports `EOPNOTSUPP` instead of `ENOSYS`.
- Review fixes: the main's residency is no longer a closable reference, so `RTLD_DEFAULT` and
  handle 1 are always valid `dl-sym` scopes and `dl-close(1)` releases only references a
  `dl-open(NULL)` returned (D8). The `err` rule covers every `dl-open`/`dl-sym` failure,
  including on non-dynamic images (restarts and unwinds excepted). A missing loader gate is
  `EOPNOTSUPP` and a fault writing `*handle` `EFAULT` (D2). v2 side modules have their
  `wasixv2.abi` descriptor checked on their image bytes before linking (`ENOEXEC` with the
  reason; v1 side modules exempt). A NULL `search-path` means none, as documented.

### Step 8 (contract docs, context guard)

- The signal-delivery counter lives in each instance's `ExecEnv`. A task runs on one
  instance, and contexts share it, so this is the per-task counter the proposal asks for. A
  vfork child borrows the parent's instance, but context operations are already refused there.
- The guard covers WASIX v2 delivery (`exec::signal::deliver`) only. The v1 adapter
  delivers signals through its own path and keeps v1's behaviour, consistent with the rule
  of preserving v1 semantics in the adapter.
- A ready-made backing-signature check already existed in `closures.rs` (`closure-prepare`
  → `EINVAL`); step 8 only documents it.

### Toolchain and validation

- The host now requires the `@required-global`/`@required-table` exports (`__stack_pointer`,
  `__tls_base`, `__indirect_function_table`) when a use needs them. A module linked by hand with
  plain `wasm-ld` exports none of them. To enable signals and threads, wasixcc (or the wasixv2 clang driver) must pass
  `--export=__stack_pointer --export=__tls_base --export-table` for static programs and
  `--export=__tls_base` for PIE mains. These are feature requirements, never a global process-start requirement: `ExecEnv` keeps an optional stack pointer, and missing stack support fails only signal registration/thread creation with `EOPNOTSUPP`. The end-to-end checks cover ordinary execution and reflection without a stack-pointer export, plus both per-use failures.
- libc's `__clone` drops `CLONE_DETACHED` before `thread-spawn`: musl's `pthread_create` passes
  it and clone3 refuses it, as Linux does.
- Generator (review nits): constant docs are emitted whole; the ext header's unsigned
  `#define`s carry a `U`/`ULL` suffix (hex for flags and large values); `@guest-exports` is
  validated (identifier names, `@noreturn` without a result, `function-table` only for tables,
  colliding generated names); scalar prototype parameters use the header's index/handle
  aliases. Pointer parameters stay `void *`: musl's `-Werror=incompatible-pointer-types` and
  hand-written callers (`setjmp`'s `__jb`) would need edits outside the generator.
- `AT_HWCAP2` is not emitted yet (step 10); `stack-save`'s doc now says a host *may* advertise
  asyncify support, so absence of the bit does not mean absence of support.
- Not implemented (out of scope for steps 1–8): step 9 (freeze tag), and step 10
  (HWCAP/HWCAP2 bits, crt emission of the `wasixv2.abi` descriptor, the WIT64 drafts and the
  `wasixv2_64` refusal, the libc wasm64 skeleton). The v2 libffi port's switch to
  `CALL_DYNAMIC_LAX` lives in wasix-org/libffi and is not part of this repository.

### Owner follow-up verification

- Source analysis, sealing, safe side-module loading, rejection before start side effects,
  closure reprepare, mutable-table reflection, compiled-only fallback and missing-stack
  behavior pass the exec/dylink/runtime tests. The C-API extension tests cover active and
  inactive bindings, private C-API table mutation, unknown-hook fallback and SDK admission.
- The rebuilt CLI runs a source-built C probe that requires `CACHEABLE=1`, including the
  usual C-API extension. The rebuilt EH libc sysroot's warning fixture passes for unavailable,
  unimplemented, invalid and successful signal registration; it checks one warning, quiet
  default/ignored handlers and queries, preserved errno, and continued execution.
- Native clippy, rustfmt, C formatting and spelling checks pass. Browser facade checks pass;
  the SDK compile also covers the source-analysis handoff on its worker path. Existing
  browser unused-field and SDK pedantic warnings are unchanged.
- The optimized threaded facade lifecycle suite passes on Chromium 156 with JSPI, including
  cacheable reflection, known empty signatures, unexported active-element callback delivery,
  and rejection of genuinely untyped runtime-created entries without writes or invocation.
  The scoped entry/seccomp/ptrace tests pass after moving the spawn snapshot out of ordinary
  call records; exec and machine tests pass with guest-entry eligibility cached at binding.
