# CI-01 · Restore host-operation names on the native trace path

Private main 81d8d915 runs Linux x86-64 Bash correctly through
vendor/wasmer-next/wlk/crates/native. tests/smoke.rs:794–877 validates
the output files, shared offsets, pipeline and command substitution. Every
content assertion passed in the isolated Linux run. Only the final trace
assertion failed. src/main.rs::handle_request (502) emits a number and
result for a host object. hostops.rs::handle (92–98) translates both
SYS_pipe and SYS_pipe2 to hostops::pipe (178), which uses libc::pipe2.
The alternate newfd.rs:41–55 translation already calls this operation Pipe2.
The real Bash trace contained successful host call 22 twice.

Keep the host-object route, original number and signed raw result. Append
the canonical operation name for descriptor-management calls only when
tracing is enabled. Use the ABI spellings in syscalls/src/generated.rs,
including Pipe2 for the legacy zero-flag alias. Leave other host messages
unchanged. Never reroute the call or relax the Bash assertion. Add a check
using the required poll fixture, which issues SYS_pipe2 itself, plus coverage
of the fallback and trace-disabled path. Run both against actual static
fixtures in an isolated x86-64 Linux guest.

Compare the original and new diagnostic representation on identical cases,
including negative results. Check unchanged output without tracing. No
descriptor ownership, permissions, syscall behavior, kernel or guest ABI
changes are intended. This repairs a CI regression and does not implement
a WASIX shell distribution or complete any product capability by itself.
