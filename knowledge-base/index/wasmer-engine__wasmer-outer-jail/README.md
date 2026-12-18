# Crate Index: `wasmer-outer-jail` (`vendor/wasmer-engine/lib/outer-jail`)

- **Source tree:** `wasmer-engine` · **Files:** `7` · **Lines:** `3325` · **Functions:** `68` (`32` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/landlock.rs` | 402 | 5 (4) | `unsafe` | Landlock rule planning (portable) and enforcement (Linux only). |
| `src/lib.rs` | 183 | 4 (3) | — | # wasmer-outer-jail |
| `src/linux.rs` | 121 | 4 (1) | `unsafe` | The Linux enforcement sequence. |
| `src/policy.rs` | 203 | 19 (18) | — | The declarative description of what a jailed worker may do. |
| `src/seccomp.rs` | 624 | 17 (6) | `mmap-cow` | A portable builder for the seccomp-bpf allowlist. |
| `src/syscalls.rs` | 1131 | 0 (0) | `mmap-cow` | Linux system call numbers for x86-64 and AArch64. |
| `src/tests.rs` | 661 | 19 (0) | `mmap-cow` | Host-independent tests for policy validation, Landlock planning and the |
